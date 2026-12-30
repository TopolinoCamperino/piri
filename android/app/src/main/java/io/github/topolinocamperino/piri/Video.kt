package io.github.topolinocamperino.piri

import android.graphics.SurfaceTexture
import android.media.MediaCodec
import android.media.MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency
import android.media.MediaFormat
import android.os.Build
import android.util.Log
import android.view.Surface
import java.io.IOException
import java.nio.ByteBuffer
import kotlin.concurrent.thread

/**
 * Decodifica H.264 con il chip del telefono e disegna in [texture].
 *
 * La texture appartiene alla sessione e non alla vista: il PC manda l'immagine completa solo
 * all'inizio, quindi il decodificatore deve sopravvivere quando si esce e si rientra.
 */
class Video(
    private val texture: SurfaceTexture,
    private val resized: (Int, Int) -> Unit,
    private val shown: () -> Unit,
    private val ack: (Int) -> Unit,
) {
    private val surface = Surface(texture)
    private var codec: MediaCodec? = null
    private var output: Thread? = null
    private var sps: Sps? = null
    private val info = MediaCodec.BufferInfo()
    @Volatile private var running = false
    @Volatile private var fed = 0
    @Volatile private var fedAt = 0L
    private var acked = 0

    /** Con l'app nascosta non si conferma nulla: il PC smette da sé di inviare fotogrammi. */
    @Volatile var visible = true

    /** Chiamata dal thread di rete. */
    fun feed(seq: Int, data: ByteBuffer) {
        val found = Sps.find(data)
        if (found != null && !found.same(sps)) {
            stop()
            start(found)
            sps = found
            resized(found.width, found.height)
        }
        // Senza intestazione non c'è ancora nulla da decodificare.
        val c = codec ?: return ack(seq)
        val until = System.nanoTime() + 3_000_000_000
        while (true) {
            val i = c.dequeueInputBuffer(20_000)
            if (i >= 0) {
                val size = data.remaining()
                val room = c.getInputBuffer(i)!!
                if (room.capacity() < size) throw IOException("fotogramma troppo grande")
                room.clear()
                room.put(data)
                fedAt = System.nanoTime()
                fed = seq
                c.queueInputBuffer(i, 0, size, stamp(seq), 0)
                return
            }
            if (!running || System.nanoTime() > until) throw IOException("decodificatore fermo")
        }
    }

    private fun start(size: Sps) {
        val candidates = buildList {
            if (!useSoftware) add { MediaCodec.createDecoderByType(MIME) }
            add { MediaCodec.createByCodecName("c2.android.avc.decoder") }
            add { MediaCodec.createByCodecName("OMX.google.h264.decoder") }
        }
        for (create in candidates) {
            val c = runCatching { create() }.getOrNull() ?: continue
            try {
                val format = MediaFormat.createVideoFormat(MIME, size.width, size.height)
                format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, maxOf(2 shl 20, size.width * size.height))
                format.setInteger(MediaFormat.KEY_PRIORITY, 0)
                if (Build.VERSION.SDK_INT >= 30 && c.codecInfo.getCapabilitiesForType(MIME).isFeatureSupported(FEATURE_LowLatency)) {
                    format.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
                }
                c.configure(format, surface, null, 0)
                c.start()
                codec = c
                running = true
                output = thread(name = "piri-video", priority = Thread.MAX_PRIORITY) { drain(c) }
                return
            } catch (e: Exception) {
                Log.w("PIRI", "decodificatore scartato", e)
                c.release()
            }
        }
        throw IOException("nessun decodificatore H.264")
    }

    private fun drain(c: MediaCodec) {
        try {
            while (running) {
                var i = c.dequeueOutputBuffer(info, 10_000)
                var last = -1
                var seq = 0
                // Se ne sono usciti più d'uno si mostra solo l'ultimo.
                while (i >= 0) {
                    if (last >= 0) c.releaseOutputBuffer(last, false)
                    last = i
                    seq = (info.presentationTimeUs / STEP).toInt()
                    i = c.dequeueOutputBuffer(info, 0)
                }
                if (last >= 0) {
                    c.releaseOutputBuffer(last, visible)
                    if (visible) shown()
                    confirm(seq)
                } else if (System.nanoTime() - fedAt > 40_000_000) {
                    // Alcuni chip trattengono un fotogramma: senza conferma il PC aspetterebbe per sempre.
                    confirm(fed)
                }
            }
        } catch (e: IllegalStateException) {
            if (running) {
                Log.w("PIRI", "decodificatore interrotto", e)
                useSoftware = e is MediaCodec.CodecException && !e.isTransient && visible
                running = false
            }
        }
    }

    private fun confirm(seq: Int) {
        if (!visible || Integer.compareUnsigned(seq, acked) <= 0) return
        acked = seq
        ack(seq)
    }

    private fun stop() {
        running = false
        output?.join()
        codec?.let { runCatching { it.stop() }; it.release() }
        codec = null
    }

    /** Da chiamare quando il thread di rete ha finito. */
    fun release() {
        stop()
        surface.release()
    }

    private companion object {
        const val MIME = "video/avc"
        const val STEP = 1000L

        /** Dopo un errore del chip si passa al decodificatore di Android. */
        @Volatile var useSoftware = false

        fun stamp(seq: Int) = (seq.toLong() and 0xffffffffL) * STEP
    }
}
