package io.github.topolinocamperino.piri

import java.nio.ByteBuffer

/** Le dimensioni dell'immagine, lette dall'intestazione H.264 (SPS) di un fotogramma completo. */
class Sps private constructor(val width: Int, val height: Int, private val raw: ByteArray) {
    fun same(other: Sps?) = other != null && raw.contentEquals(other.raw)

    /** Legge un bit alla volta. */
    private class Bits(private val b: ByteArray) {
        private var at = 0
        fun bit(): Int = (b[at shr 3].toInt() shr (7 - (at++ and 7))) and 1
        fun bits(n: Int): Int = (0 until n).fold(0) { v, _ -> (v shl 1) or bit() }
        /** Numero di lunghezza variabile (Exp-Golomb). */
        fun ue(): Int {
            var zeros = 0
            while (bit() == 0) check(++zeros < 32)
            return (1 shl zeros) - 1 + bits(zeros)
        }
        fun se(): Int = ue().let { if (it and 1 == 1) (it + 1) / 2 else -it / 2 }
    }

    companion object {
        fun find(data: ByteBuffer): Sps? {
            var i = data.position()
            val end = data.limit()
            while (i + 3 < end) {
                if (data[i] == 0.toByte() && data[i + 1] == 0.toByte() && data[i + 2] == 1.toByte()) {
                    val type = data[i + 3].toInt() and 0x1f
                    if (type == 7) return parse(data, i + 4, end)
                    // L'intestazione viene sempre prima delle immagini.
                    if (type in 1..5) return null
                    i += 3
                } else {
                    i++
                }
            }
            return null
        }

        private fun parse(data: ByteBuffer, start: Int, end: Int): Sps? {
            // Toglie i byte 3 inseriti dopo due zeri e si ferma al prossimo blocco.
            val out = java.io.ByteArrayOutputStream()
            var zeros = 0
            for (i in start until end) {
                val b = data[i].toInt()
                if (zeros >= 2 && b == 3) {
                    zeros = 0
                    continue
                }
                if (zeros >= 2 && b in 0..1) break
                zeros = if (b == 0) zeros + 1 else 0
                out.write(b)
            }
            return runCatching { read(out.toByteArray()) }.getOrNull()
        }

        private fun read(raw: ByteArray): Sps {
            val b = Bits(raw)
            val profile = b.bits(8)
            b.bits(16)
            b.ue()
            var chroma = 1
            if (profile in setOf(100, 110, 122, 244, 44, 83, 86, 118, 128)) {
                chroma = b.ue()
                if (chroma == 3) b.bit()
                b.ue(); b.ue(); b.bit()
                check(b.bit() == 0) { "matrici non previste" }
            }
            b.ue()
            when (b.ue()) {
                0 -> b.ue()
                1 -> {
                    b.bit(); b.se(); b.se()
                    repeat(b.ue()) { b.se() }
                }
            }
            b.ue(); b.bit()
            val columns = b.ue() + 1
            val rows = b.ue() + 1
            val frames = b.bit()
            if (frames == 0) b.bit()
            b.bit()
            var (w, h) = columns * 16 to rows * 16 * (2 - frames)
            if (b.bit() == 1) {
                val (x, y) = (if (chroma in 1..2) 2 else 1) to (if (chroma == 1) 2 else 1) * (2 - frames)
                w -= (b.ue() + b.ue()) * x
                h -= (b.ue() + b.ue()) * y
            }
            check(w in 16..8192 && h in 16..8192)
            return Sps(w, h, raw)
        }
    }
}
