package io.github.topolinocamperino.piri

import java.io.DataInputStream
import java.io.EOFException
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder

/** Byte fatti e totali; falso per fermare tutto. */
typealias Watch = (Long, Long) -> Boolean

/** Un file o una cartella (senza `open`) da inviare. Il nome può contenere `/`. */
class Item(val name: String, val size: Long, val open: (() -> InputStream)?)

/** Dove finiscono i file ricevuti. */
interface Shelf {
    /** Il primo pezzo di ogni percorso è nuovo: qui se ne sceglie uno libero. */
    fun free(name: String): String
    fun folder(path: String)
    /** Crea un file nuovo; se la scrittura non arriva in fondo non deve restare nulla. */
    fun file(path: String, size: Long, fill: (OutputStream) -> Unit)
}

/** Stesso formato di src/transfer.rs. */
object Transfer {
    private const val CHUNK = 64 shl 10

    fun send(input: InputStream, out: OutputStream, items: List<Item>, watch: Watch) {
        val total = items.sumOf { it.size }
        out.write(long(total))
        var done = 0L
        val buf = ByteArray(CHUNK)
        for (item in items) {
            val name = item.name.toByteArray()
            if (name.size > 0xffff) throw IOException("nome troppo lungo")
            out.write(if (item.open != null) 1 else 2)
            out.write(byteArrayOf(name.size.toByte(), (name.size shr 8).toByte()))
            out.write(name)
            out.write(long(item.size))
            item.open?.invoke()?.use { file ->
                var left = item.size
                while (left > 0) {
                    val n = file.read(buf, 0, minOf(left, CHUNK.toLong()).toInt())
                    if (n <= 0) throw IOException("il file si è accorciato durante l'invio")
                    out.write(buf, 0, n)
                    left -= n
                    done += n
                    if (!watch(done, total)) throw IOException("interrotto")
                }
            }
        }
        out.write(0)
        out.flush()
        if (input.read() != 1) throw IOException("ricezione non riuscita")
    }

    /** Restituisce il numero di file ricevuti. */
    fun receive(input: DataInputStream, out: OutputStream, shelf: Shelf, watch: Watch): Int {
        val total = readLong(input)
        val roots = HashMap<String, String>()
        var done = 0L
        var files = 0
        val buf = ByteArray(CHUNK)
        while (true) {
            val kind = input.readUnsignedByte()
            if (kind == 0) break
            val length = input.readUnsignedByte() or (input.readUnsignedByte() shl 8)
            val parts = parts(String(ByteArray(length).also(input::readFully)))
            val size = readLong(input)
            if (parts.size == 1) roots[parts[0]] = shelf.free(parts[0])
            val root = roots[parts[0]] ?: throw IOException("file fuori dalla sua cartella")
            val path = (listOf(root) + parts.drop(1)).joinToString("/")
            when {
                kind == 1 && size >= 0 -> {
                    shelf.file(path, size) { file ->
                        var left = size
                        while (left > 0) {
                            val n = input.read(buf, 0, minOf(left, CHUNK.toLong()).toInt())
                            if (n < 0) throw EOFException()
                            file.write(buf, 0, n)
                            left -= n
                            done += n
                            if (!watch(done, total)) throw IOException("interrotto")
                        }
                    }
                    files++
                }
                kind == 2 && size == 0L -> shelf.folder(path)
                else -> throw IOException("voce sconosciuta")
            }
        }
        out.write(1)
        out.flush()
        return files
    }

    /** Un nome ricevuto è accettato solo se resta dentro la cartella. */
    fun parts(name: String): List<String> = name.split('/').onEach { p ->
        val fine = p.isNotEmpty() && p != "." && p != ".." && p.length <= 240 && p.none { it < ' ' || it in "<>:\"\\|?*" }
        if (!fine) throw IOException("nome di file non ammesso")
    }

    /** Un nome che Windows accetta, il più possibile uguale a quello del telefono. */
    fun windowsName(name: String): String {
        var n = name.map { if (it < ' ' || it in "<>:\"/\\|?*") '_' else it }.joinToString("")
        if (n.length > 200) {
            val ext = n.substringAfterLast('.', "").take(20)
            n = n.take(200 - ext.length - 1) + if (ext.isEmpty()) "" else ".$ext"
            if (n[199 - ext.length].isHighSurrogate()) n = n.replaceRange(199 - ext.length, 200 - ext.length, "_")
        }
        n = n.trimEnd('.', ' ').ifEmpty { "file" }
        val stem = n.substringBefore('.').trimEnd().uppercase()
        val reserved = stem in setOf("CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$") ||
            Regex("(COM|LPT)[0-9¹²³]").matches(stem)
        return if (reserved) "_$n" else n
    }

    private fun long(v: Long) = ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN).putLong(v).array()
    private fun readLong(input: DataInputStream) =
        ByteBuffer.wrap(ByteArray(8).also(input::readFully)).order(ByteOrder.LITTLE_ENDIAN).getLong()
}
