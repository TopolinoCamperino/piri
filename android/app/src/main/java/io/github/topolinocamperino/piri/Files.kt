package io.github.topolinocamperino.piri

import android.content.ContentResolver
import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Environment
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import java.io.File
import java.io.FileInputStream
import java.io.IOException
import java.io.OutputStream

fun mimeOf(name: String): String =
    MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase())
        ?: "application/octet-stream"

/** "foto.jpg" diventa "foto (2).jpg" se il nome è occupato. */
fun unused(name: String, taken: (String) -> Boolean): String {
    val dot = name.lastIndexOf('.').takeIf { it > 0 } ?: name.length
    return generateSequence(1) { it + 1 }
        .map { if (it == 1) name else "${name.take(dot)} ($it)${name.drop(dot)}" }
        .first { !taken(it) }
}

/** Una cartella dell'app. */
class FolderShelf(private val base: File) : Shelf {
    override fun free(name: String) = unused(name) { File(base, it).exists() }
    override fun folder(path: String) {
        if (!File(base, path).mkdirs()) throw IOException("cartella non creata")
    }
    override fun file(path: String, size: Long, fill: (OutputStream) -> Unit) {
        val file = File(base, path)
        if (!file.createNewFile()) throw IOException("nome ripetuto")
        try {
            file.outputStream().use(fill)
        } catch (e: Throwable) {
            file.delete()
            throw e
        }
    }
}

/** La cartella Download del telefono. Android non lascia sovrascrivere i file che ci sono già. */
class DownloadShelf(private val resolver: ContentResolver) : Shelf {
    @Suppress("DEPRECATION")
    private val root = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)

    override fun free(name: String) = unused(name) { File(root, it).exists() }
    override fun folder(path: String) {
        // Le cartelle con dei file nascono comunque; per quelle vuote si prova.
        File(root, path).mkdirs()
    }
    override fun file(path: String, size: Long, fill: (OutputStream) -> Unit) {
        val name = path.substringAfterLast('/')
        val parent = path.substringBeforeLast('/', "")
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, name)
            put(MediaStore.MediaColumns.MIME_TYPE, mimeOf(name))
            put(MediaStore.MediaColumns.RELATIVE_PATH, "${Environment.DIRECTORY_DOWNLOADS}/$parent")
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        }
        val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: throw IOException("Download non disponibile")
        try {
            (resolver.openOutputStream(uri) ?: throw IOException("Download non disponibile")).buffered(256 shl 10).use(fill)
            resolver.update(uri, ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }, null, null)
        } catch (e: Throwable) {
            resolver.delete(uri, null, null)
            throw e
        }
    }
}

/** Legge file e cartelle scelti nel telefono. */
class Picked(private val context: Context) : AutoCloseable {
    private val resolver = context.contentResolver
    private val copies = File(context.cacheDir, "invio/${System.nanoTime()}")

    fun items(uris: List<Uri>): List<Item> = uris.flatMap { uri ->
        if (DocumentsContract.isTreeUri(uri)) tree(uri) else listOf(file(uri, name(uri)))
    }

    private fun name(uri: Uri): String {
        val shown = runCatching {
            resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) c.getString(0) else null
            }
        }.getOrNull() ?: uri.lastPathSegment?.substringAfterLast('/') ?: "file"
        val ext = MimeTypeMap.getSingleton().getExtensionFromMimeType(resolver.getType(uri))
        return Transfer.windowsName(if ('.' in shown || ext == null) shown else "$shown.$ext")
    }

    /** La dimensione va detta prima di inviare: se non si conosce, si passa da una copia. */
    private fun file(uri: Uri, name: String): Item {
        val size = resolver.openAssetFileDescriptor(uri, "r")?.use { it.length } ?: -1
        if (size >= 0) return Item(name, size) { resolver.openInputStream(uri) ?: throw IOException("file non leggibile") }
        copies.mkdirs()
        val copy = File.createTempFile("file", null, copies)
        (resolver.openInputStream(uri) ?: throw IOException("file non leggibile")).use { from -> copy.outputStream().use(from::copyTo) }
        return Item(name, copy.length()) { FileInputStream(copy) }
    }

    private fun tree(tree: Uri): List<Item> {
        val root = DocumentsContract.getTreeDocumentId(tree)
        val out = ArrayList<Item>()
        val name = name(DocumentsContract.buildDocumentUriUsingTree(tree, root))
        collect(tree, root, name, out)
        return out
    }

    private fun collect(tree: Uri, id: String, path: String, out: MutableList<Item>) {
        out += Item(path, 0, null)
        val used = HashSet<String>()
        val columns = arrayOf(Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE)
        resolver.query(DocumentsContract.buildChildDocumentsUriUsingTree(tree, id), columns, null, null, null)?.use { c ->
            while (c.moveToNext()) {
                // Per Windows "A" e "a" sono lo stesso nome.
                val name = unused(Transfer.windowsName(c.getString(1) ?: "file")) { !used.add(it.lowercase()) }
                if (c.getString(2) == Document.MIME_TYPE_DIR) collect(tree, c.getString(0), "$path/$name", out)
                else out += file(DocumentsContract.buildDocumentUriUsingTree(tree, c.getString(0)), "$path/$name")
            }
        }
    }

    override fun close() {
        copies.deleteRecursively()
    }
}
