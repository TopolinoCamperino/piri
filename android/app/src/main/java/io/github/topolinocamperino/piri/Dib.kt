package io.github.topolinocamperino.piri

import java.io.InputStream
import java.io.OutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder

/** Le immagini negli appunti di Windows (CF_DIB): un file BMP senza i primi 14 byte. */
object Dib {
    private const val HEADER = 40

    fun size(width: Int, height: Int): Long = HEADER + stride(width).toLong() * height
    private fun stride(width: Int) = (width * 3 + 3) / 4 * 4

    /** 24 bit, righe dal basso. `row(y, punti)` riempie una riga di colori ARGB; il trasparente diventa bianco. */
    fun write(out: OutputStream, width: Int, height: Int, row: (Int, IntArray) -> Unit) {
        val head = ByteBuffer.allocate(HEADER).order(ByteOrder.LITTLE_ENDIAN)
        head.putInt(HEADER).putInt(width).putInt(height).putShort(1).putShort(24)
        head.putInt(0).putInt(stride(width) * height)
        out.write(head.array())
        val line = ByteArray(stride(width))
        val pixels = IntArray(width)
        for (y in height - 1 downTo 0) {
            row(y, pixels)
            for (x in 0 until width) {
                val p = pixels[x]
                val a = p ushr 24
                for (c in 0..2) line[x * 3 + c] = (((p shr (8 * c) and 0xff) * a + 255 * (255 - a)) / 255).toByte()
            }
            out.write(line)
        }
    }

    /** I 14 byte che mancano, ricavati dall'inizio dell'immagine. */
    fun fileHeader(start: ByteArray, size: Long): ByteArray {
        val b = ByteBuffer.wrap(start).order(ByteOrder.LITTLE_ENDIAN)
        val head = b.getInt(0)
        val bits = b.getShort(14).toInt()
        val masks = if (head == HEADER) when (b.getInt(16)) { 3 -> 12; 6 -> 16; else -> 0 } else 0
        val colors = b.getInt(32).let { if (it == 0 && bits <= 8) 1 shl bits else it }
        return ByteBuffer.allocate(14).order(ByteOrder.LITTLE_ENDIAN)
            .put('B'.code.toByte()).put('M'.code.toByte())
            .putInt((size + 14).toInt()).putInt(0)
            .putInt(14 + head + masks + colors * 4).array()
    }

    fun toBmp(input: InputStream, size: Long, out: OutputStream) {
        val start = ByteArray(HEADER)
        var got = 0
        while (got < HEADER) got += input.read(start, got, HEADER - got).also { check(it > 0) { "immagine non valida" } }
        out.write(fileHeader(start, size))
        out.write(start)
        check(input.copyTo(out) == size - HEADER) { "immagine non valida" }
    }
}
