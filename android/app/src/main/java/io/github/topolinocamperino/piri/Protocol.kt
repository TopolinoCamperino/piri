package io.github.topolinocamperino.piri

import java.io.DataInputStream
import java.io.IOException
import java.io.OutputStream
import java.net.Socket
import java.nio.ByteBuffer
import java.nio.ByteOrder

/** Gli stessi messaggi di src/protocol.rs: tipo (1 byte), lunghezza (4 byte), contenuto. */
object Protocol {
    const val PORT = 47110
    val HELLO = byteArrayOf('P'.code.toByte(), 'I'.code.toByte(), 'R'.code.toByte(), 'I'.code.toByte(), 4)

    const val SESSION = 0
    const val PUSH = 1
    const val PULL = 2
    const val CLIP_PUSH = 3
    const val CLIP_PULL = 4
    const val DEVICES = 5

    const val MAX_DOWN = 32 shl 20
    const val MAX_TEXT = 1 shl 20

    fun greet(socket: Socket, purpose: Int) = socket.getOutputStream().write(HELLO + purpose.toByte())
}

enum class Answer { ACCEPTED, REFUSED, BUSY, VERSION, NOTHING, NO_USER, TOO_BIG }

/** Dal telefono al PC. */
sealed class Up(private val kind: Int) {
    protected open val body: ByteArray get() = ByteArray(0)

    /** Posizione nello schermo mostrato, da 0 a 65535 su ogni asse. */
    data class Move(val x: Int, val y: Int) : Up(1) {
        override val body get() = shorts(x, y)
    }
    /** 0 sinistro, 1 destro, 2 centrale, 3 indietro, 4 avanti. */
    data class Button(val id: Int, val down: Boolean) : Up(2) {
        override val body get() = byteArrayOf(id.toByte(), down.byte())
    }
    data class Wheel(val x: Int, val y: Int) : Up(3) {
        override val body get() = shorts(x, y)
    }
    data class Key(val scan: Int, val ext: Boolean, val down: Boolean) : Up(4) {
        override val body get() = byteArrayOf(scan.toByte(), (scan shr 8).toByte(), ext.byte(), down.byte())
    }
    data object ReleaseAll : Up(5)
    data class Ack(val seq: Int) : Up(6) {
        override val body get() = int(seq)
    }
    data class Screen(val index: Int) : Up(7) {
        override val body get() = byteArrayOf(index.toByte())
    }
    data object Ping : Up(8)
    data class Clipboard(val text: String) : Up(9) {
        override val body get() = text.toByteArray()
    }
    /** Disposizione di tastiera con cui il PC deve leggere i tasti (KLID di Windows). */
    data class Layout(val id: Int) : Up(10) {
        override val body get() = int(id)
    }

    fun write(out: OutputStream) {
        val b = body
        out.write(kind)
        out.write(int(b.size))
        out.write(b)
    }

    protected companion object {
        fun Boolean.byte(): Byte = if (this) 1 else 0
        fun int(v: Int): ByteArray = ByteBuffer.allocate(4).order(ByteOrder.LITTLE_ENDIAN).putInt(v).array()
        fun shorts(a: Int, b: Int): ByteArray =
            ByteBuffer.allocate(4).order(ByteOrder.LITTLE_ENDIAN).putShort(a.toShort()).putShort(b.toShort()).array()
    }
}

/** Dal PC al telefono. */
sealed class Down {
    data class Reply(val answer: Answer) : Down()
    data class Screens(val count: Int, val current: Int) : Down()
    class Video(val seq: Int, val data: ByteBuffer) : Down()
    data class Cursor(val shape: Int) : Down()
    data class Latency(val ms: Int) : Down()
    data object Ping : Down()
    data class Clipboard(val text: String) : Down()
    data object ClipboardOffer : Down()
    data class Devices(val json: String) : Down()

    companion object {
        fun read(input: DataInputStream): Down {
            val head = ByteArray(5).also(input::readFully)
            val kind = head[0].toInt()
            val size = ByteBuffer.wrap(head, 1, 4).order(ByteOrder.LITTLE_ENDIAN).getInt()
            val max = if (kind == 7) Protocol.MAX_TEXT else Protocol.MAX_DOWN
            if (size !in 0..max) throw IOException("messaggio troppo grande")
            val b = ByteBuffer.wrap(ByteArray(size).also(input::readFully)).order(ByteOrder.LITTLE_ENDIAN)
            fun byte() = b.get().toInt() and 0xff
            return when {
                kind == 1 && size == 1 -> Reply(Answer.entries.getOrNull(byte()) ?: throw IOException("risposta sconosciuta"))
                kind == 2 && size == 2 -> Screens(byte(), byte())
                kind == 3 && size >= 4 -> Video(b.getInt(), b.slice())
                kind == 4 && size == 1 -> Cursor(byte())
                kind == 5 && size == 2 -> Latency(b.getShort().toInt() and 0xffff)
                kind == 6 && size == 0 -> Ping
                kind == 7 -> Clipboard(String(b.array()))
                kind == 8 && size == 0 -> ClipboardOffer
                kind == 9 -> Devices(String(b.array()))
                else -> throw IOException("messaggio sconosciuto")
            }
        }

        /** La risposta a una connessione appena aperta. */
        fun answer(input: DataInputStream): Answer =
            (read(input) as? Reply)?.answer ?: throw IOException("attesa una risposta")
    }
}
