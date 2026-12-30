package io.github.topolinocamperino.piri

import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.IOException
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread

enum class End { UNREACHABLE, REFUSED, BUSY, VERSION, CLOSED }

/** Il collegamento con un PC: legge i messaggi su un proprio thread e invia gli eventi da un altro. */
class Link(
    private val address: InetAddress,
    private val connected: () -> Unit,
    private val received: (Down) -> Unit,
    private val ended: (End) -> Unit,
) {
    private val events = LinkedBlockingQueue<Up>()
    private val socket = Socket()
    @Volatile private var closed = false

    init {
        thread(name = "piri-link") {
            val end = run()
            closed = true
            runCatching { socket.close() }
            ended(end)
        }
    }

    fun send(event: Up) {
        if (!closed) events.put(event)
    }

    fun close() {
        closed = true
        runCatching { socket.close() }
    }

    private fun run(): End {
        try {
            socket.tcpNoDelay = true
            socket.connect(InetSocketAddress(address, Protocol.PORT), CONNECT)
        } catch (_: IOException) {
            return End.UNREACHABLE
        }
        try {
            socket.soTimeout = 6000
            Protocol.greet(socket, Protocol.SESSION)
            val input = DataInputStream(socket.getInputStream().buffered(256 shl 10))
            when (Down.answer(input)) {
                Answer.ACCEPTED -> {}
                Answer.REFUSED -> return End.REFUSED
                Answer.BUSY -> return End.BUSY
                else -> return End.VERSION
            }
            connected()
            thread(name = "piri-events") { sendEvents() }
            while (!closed) received(Down.read(input))
        } catch (_: Exception) {
            // Linea caduta, PC spento o video illeggibile: in ogni caso la sessione è finita.
        }
        return End.CLOSED
    }

    private fun sendEvents() {
        val batch = ByteArrayOutputStream()
        try {
            while (!closed) {
                var next: Up? = events.poll(1, TimeUnit.SECONDS) ?: Up.Ping
                batch.reset()
                while (next != null) {
                    val event: Up = next
                    next = events.poll()
                    // Di più spostamenti di fila conta solo l'ultimo.
                    if (event is Up.Move && next is Up.Move) continue
                    event.write(batch)
                }
                batch.writeTo(socket.getOutputStream())
            }
        } catch (_: IOException) {
            runCatching { socket.close() }
        }
    }

    companion object {
        const val CONNECT = 8000

        /** Una connessione a parte, per file, appunti ed elenco dei PC. */
        fun <T> side(address: InetAddress, purpose: Int, connect: Int = CONNECT, read: Int = 30_000, use: (Socket, DataInputStream, Answer) -> T): T =
            Socket().use { s ->
                s.connect(InetSocketAddress(address, Protocol.PORT), connect)
                s.soTimeout = read
                Protocol.greet(s, purpose)
                val input = DataInputStream(s.getInputStream().buffered(64 shl 10))
                use(s, input, Down.answer(input))
            }
    }
}
