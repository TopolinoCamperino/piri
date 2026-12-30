package io.github.topolinocamperino.piri

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.ContentResolver
import android.content.Context
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.net.Uri
import androidx.core.content.FileProvider
import java.io.DataInputStream
import java.io.File
import java.io.FilterInputStream
import java.io.IOException
import java.io.InputStream
import java.net.InetAddress
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.zip.Deflater
import java.util.zip.DeflaterOutputStream
import java.util.zip.InflaterInputStream

sealed class Content {
    data class Text(val text: String) : Content()
    data class Image(val uri: Uri) : Content()
    data class Files(val uris: List<Uri>) : Content()
}

/** Appunti condivisi tra il telefono e i PC collegati. */
object Clips {
    private const val OURS = "PIRI"
    private const val MAX_FILES = 500L shl 20
    private const val MAX_IMAGE = 128 shl 20
    /** Oltre, un'immagine copiata si riduce: 16 milioni di punti sono 48 MB negli appunti di Windows. */
    private const val MAX_PIXELS = 16_000_000

    /** Numero dell'ultima copia: un trasferimento di una copia precedente va abbandonato. */
    @Volatile var latest = 0L
        private set
    private var last: Content? = null
    private var seen = 0L
    private var focused = false
    private lateinit var context: Context
    private val manager by lazy { context.getSystemService(ClipboardManager::class.java) }

    fun start(app: Context) {
        context = app
        manager.addPrimaryClipChangedListener { check() }
    }

    /** Android fa leggere gli appunti solo all'app in primo piano. */
    fun focus(now: Boolean) {
        focused = now
        check()
    }

    fun newer(): Long = ++latest

    /** Se è stato copiato qualcosa di nuovo lo manda ai PC collegati. */
    private fun check(): Boolean {
        val live = Sessions.all.values.filter { it.state == Session.State.LIVE }
        if (!focused || live.isEmpty()) return false
        val about = manager.primaryClipDescription ?: return false
        if (about.timestamp == seen) return false
        seen = about.timestamp
        if (about.label == OURS) return false
        newer()
        last = if (private(about)) null else read()
        last?.let { content -> live.forEach { it.push(content, latest) } }
        return true
    }

    /** Ciò che i gestori di password marcano come riservato non esce dal telefono. */
    private fun private(about: ClipDescription) = about.extras?.getBoolean("android.content.extra.IS_SENSITIVE") == true

    private fun read(): Content? {
        val clip = manager.primaryClip ?: return null
        val items = (0 until clip.itemCount).map(clip::getItemAt)
        val uris = items.mapNotNull { it.uri }.filter { it.scheme == ContentResolver.SCHEME_CONTENT }
        if (uris.isEmpty()) {
            val text = items.joinToString("\n") { it.coerceToText(context) }
            return Content.Text(text).takeIf { text.isNotEmpty() && text.toByteArray().size <= Protocol.MAX_TEXT * 9 / 10 }
        }
        val image = uris.size == 1 && context.contentResolver.getType(uris[0])?.startsWith("image/") == true
        return if (image) Content.Image(uris[0]) else Content.Files(uris)
    }

    /** Un PC si è appena collegato: riceve subito ciò che è già copiato qui. */
    fun greet(session: Session, first: Boolean) {
        if (check() || !first) return
        last?.let { session.push(it, latest) }
    }

    fun received(from: Session, text: String) {
        val clean = text.replace("\r\n", "\n")
        share(from, Content.Text(clean), ClipData.newPlainText(OURS, clean))
    }

    fun received(from: Session, files: List<File>, copy: Long) {
        if (copy != latest) return
        val plain = files.filter { it.isFile }
        if (plain.isEmpty()) return
        val uris = plain.map { uri(context, it) }
        val clip = ClipData(OURS, uris.map { context.contentResolver.getType(it) }.distinct().toTypedArray(), ClipData.Item(uris[0]))
        uris.drop(1).forEach { clip.addItem(ClipData.Item(it)) }
        val image = uris.size == 1 && plain[0].name.endsWith(".png")
        share(from, if (image) Content.Image(uris[0]) else Content.Files(uris), clip)
    }

    private fun share(from: Session, content: Content, clip: ClipData) {
        newer()
        last = content
        runCatching { manager.setPrimaryClip(clip) }
        Sessions.all.values.filter { it !== from }.forEach { it.push(content, latest) }
    }

    fun uri(context: Context, file: File): Uri = FileProvider.getUriForFile(context, "${context.packageName}.file", file)

    // Da qui in poi si lavora su un thread a parte.

    /** Falso se i file sono troppo grandi per gli appunti. */
    fun push(context: Context, to: InetAddress, content: Content, watch: Watch): Boolean {
        fun <T> connection(use: (java.io.OutputStream, DataInputStream) -> T) = Link.side(to, Protocol.CLIP_PUSH) { s, input, answer ->
            if (answer != Answer.ACCEPTED) throw IOException("rifiutato")
            use(s.getOutputStream().buffered(64 shl 10), input)
        }
        if (content is Content.Files) Picked(context).use { picked ->
            val items = picked.items(content.uris)
            if (items.sumOf { it.size } > MAX_FILES) return false
            connection { out, input ->
                out.write(2)
                Transfer.send(input, out, items, watch)
            }
            return true
        }
        val source = ImageDecoder.createSource(context.contentResolver, (content as Content.Image).uri)
        val bitmap = ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
            decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            var sample = 1
            while (info.size.width / sample * (info.size.height / sample) > MAX_PIXELS) sample++
            decoder.setTargetSampleSize(sample)
        }
        val packed = File.createTempFile("immagine", null, context.cacheDir)
        try {
            val deflater = Deflater(Deflater.BEST_SPEED)
            DeflaterOutputStream(packed.outputStream().buffered(), deflater, 64 shl 10).use { out ->
                Dib.write(out, bitmap.width, bitmap.height) { y, row -> bitmap.getPixels(row, 0, row.size, 0, y, row.size, 1) }
            }
            deflater.end()
            val total = packed.length()
            connection { out, input ->
                val head = ByteBuffer.allocate(9).order(ByteOrder.LITTLE_ENDIAN).put(1)
                out.write(head.putInt(Dib.size(bitmap.width, bitmap.height).toInt()).putInt(total.toInt()).array())
                Counted(packed.inputStream(), total, watch).use { it.copyTo(out, 64 shl 10) }
                out.flush()
                if (input.read() != 1) throw IOException("ricezione non riuscita")
            }
        } finally {
            packed.delete()
        }
        return true
    }

    /** I file arrivati; nessuno se superano il limite, `null` se sul PC non c'è più nulla. */
    fun pull(context: Context, from: InetAddress, watch: Watch): List<File>? = Link.side(from, Protocol.CLIP_PULL) { s, input, answer ->
        if (answer == Answer.TOO_BIG) return@side emptyList()
        if (answer != Answer.ACCEPTED) throw IOException("rifiutato")
        val folder = fresh(File(context.cacheDir, "appunti"))
        try {
            when (input.readUnsignedByte()) {
                0 -> null
                1 -> listOf(image(input, folder, watch)).also { s.getOutputStream().write(1) }
                2 -> {
                    Transfer.receive(input, s.getOutputStream(), FolderShelf(folder)) { done, total ->
                        total <= MAX_FILES && done <= MAX_FILES && watch(done, total)
                    }
                    folder.listFiles()?.sorted()?.ifEmpty { null }
                }
                else -> throw IOException("appunti sconosciuti")
            }
        } catch (e: Throwable) {
            folder.deleteRecursively()
            throw e
        }
    }

    private fun image(input: DataInputStream, folder: File, watch: Watch): File {
        val size = Integer.reverseBytes(input.readInt())
        val packed = Integer.reverseBytes(input.readInt())
        if (size !in 41..MAX_IMAGE || packed !in 1..MAX_IMAGE + (1 shl 20)) throw IOException("immagine troppo grande")
        val bmp = File(folder, "immagine.bmp")
        val limited = Counted(input, packed.toLong(), watch)
        bmp.outputStream().buffered().use { Dib.toBmp(InflaterInputStream(limited), size.toLong(), it) }
        limited.skipRest()
        val bitmap = ImageDecoder.decodeBitmap(ImageDecoder.createSource(bmp)) { decoder, _, _ ->
            decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
        }
        bmp.delete()
        // Molti programmi lasciano a zero la trasparenza, che negli appunti di Windows non conta.
        bitmap.setHasAlpha(false)
        val png = File(folder, "PIRI-${folder.name}.png")
        png.outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
        return png
    }

    /** Una cartella vuota. Quelle di più di un giorno fa si cancellano. */
    private fun fresh(base: File): File {
        val now = System.currentTimeMillis()
        base.listFiles()?.filter { now - it.lastModified() > 24 * 3600_000 }?.forEach { it.deleteRecursively() }
        return File(base, now.toString()).also { if (!it.mkdirs()) throw IOException("cartella non creata") }
    }

    /** Legge al massimo `total` byte, raccontando l'andamento. */
    private class Counted(from: InputStream, private val total: Long, private val watch: Watch) : FilterInputStream(from) {
        private var done = 0L
        override fun read(): Int = ByteArray(1).let { if (read(it, 0, 1) < 0) -1 else it[0].toInt() and 0xff }
        override fun read(b: ByteArray, off: Int, len: Int): Int {
            if (done == total) return -1
            val n = super.read(b, off, minOf(len.toLong(), total - done).toInt())
            if (n > 0) done += n
            if (!watch(done, total)) throw IOException("interrotto")
            return n
        }
        fun skipRest() {
            val b = ByteArray(8192)
            while (read(b, 0, b.size) >= 0) Unit
        }
    }
}
