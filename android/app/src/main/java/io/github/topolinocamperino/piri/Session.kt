package io.github.topolinocamperino.piri

import android.content.Context
import android.graphics.SurfaceTexture
import android.net.ConnectivityManager
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import java.io.File
import java.net.InetAddress
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread

/** L'andamento di file e appunti, mostrato in basso. */
data class Status(val kind: Kind, val progress: Float = 0f, val files: List<File> = emptyList()) {
    enum class Kind {
        SENDING, RECEIVING, SENT, SAVED, FAILED, NOTHING_COPIED, NOBODY,
        COPYING, READY, TOO_BIG,
        /** Con una rete a consumo le copie del PC si prendono solo su richiesta. */
        OFFERED,
    }
    val running get() = kind == Kind.SENDING || kind == Kind.RECEIVING || kind == Kind.COPYING
}

/** Una sessione con un PC. Tutto ciò che è pubblico appartiene al thread dell'interfaccia. */
class Session(private val context: Context, val pc: Pc) {
    enum class State { CONNECTING, LIVE, RECONNECTING, ENDED }

    interface Listener {
        /** È cambiato qualcosa tra stato, schermi, ritardo e trasferimenti. */
        fun changed()
        fun picture()
        fun cursor()
    }

    var listener: Listener? = null
    var state = State.CONNECTING
        private set
    var end = End.CLOSED
        private set
    var screens = 1
        private set
    var screen = 0
        private set
    var latency = 0
        private set
    var pointer = 0
        private set
    var width = 0
        private set
    var height = 0
        private set
    /** Vero dal primo fotogramma. */
    var drawn = false
        private set
    var status: Status? = null
        private set
    /** Posizione del puntatore, da 0 a 1. */
    var x = 0.5f
    var y = 0.5f

    val texture = SurfaceTexture(false)
    val address: InetAddress = InetAddress.getByName(pc.ip)

    private val main = Handler(Looper.getMainLooper())
    private var link: Link? = null
    @Volatile private var video: Video? = null
    private var closed = false
    private var visible = true
    private var frames = 0
    private var tries = 0
    private var liveAt = 0L

    init {
        connect()
    }

    fun send(event: Up) {
        link?.send(event)
    }

    // Collegamento

    private fun connect() {
        drawn = false
        frames = 0
        // Ogni collegamento ha il proprio decodificatore: gli eventi in ritardo del precedente si riconoscono.
        lateinit var mine: Link
        fun post(action: () -> Unit) = main.post { if (link === mine) action() }
        val v = Video(
            texture,
            resized = { w, h -> post { width = w; height = h; listener?.picture() } },
            shown = { post(::frame) },
            ack = { seq -> mine.send(Up.Ack(seq)) },
        )
        v.visible = visible
        video = v
        mine = Link(
            address,
            connected = { post(::live) },
            received = { message ->
                if (message is Down.Video) v.feed(message.seq, message.data) else post { receive(message) }
            },
            ended = { end ->
                v.release()
                post { ended(end) }
            },
        )
        link = mine
    }

    private fun live() {
        val first = state != State.RECONNECTING
        state = State.LIVE
        liveAt = System.nanoTime()
        send(Up.Layout(Settings.layout(context).id))
        Clips.greet(this, first)
        Sessions.changed()
        listener?.changed()
        pump()
    }

    private fun frame() {
        if (frames++ == 0) {
            drawn = true
            listener?.changed()
        }
    }

    private fun receive(message: Down) {
        when (message) {
            is Down.Screens -> {
                screens = message.count
                screen = message.current
                listener?.changed()
            }
            is Down.Cursor -> {
                pointer = message.shape
                listener?.cursor()
            }
            // Appena rientrati la media del PC comprende ancora la pausa.
            is Down.Latency -> if (frames > 60) {
                latency = message.ms
                listener?.changed()
            }
            is Down.Clipboard -> Clips.received(this, message.text)
            is Down.ClipboardOffer -> {
                val metered = context.getSystemService(ConnectivityManager::class.java).isActiveNetworkMetered
                if (metered) show(Status(Status.Kind.OFFERED)) else pullClipboard()
            }
            else -> {}
        }
    }

    private fun ended(why: End) {
        end = why
        link = null
        latency = 0
        if (state == State.LIVE && System.nanoTime() - liveAt > 10_000_000_000) tries = 0
        // Passando da Wi-Fi a rete mobile la linea cade: si riprova da soli. Finché il PC non se ne
        // accorge risponde "occupato".
        val again = state == State.LIVE || (state == State.RECONNECTING && why != End.REFUSED && why != End.VERSION)
        if (!closed && again && tries < DELAYS.size) {
            state = State.RECONNECTING
            if (visible) main.postDelayed(::reconnect, DELAYS[tries++])
        } else {
            state = State.ENDED
        }
        Sessions.changed()
        listener?.changed()
    }

    private fun reconnect() {
        if (!closed && visible && link == null && state == State.RECONNECTING) connect()
    }

    fun again() {
        if (state != State.ENDED || closed) return
        state = State.CONNECTING
        tries = 0
        connect()
        Sessions.changed()
        listener?.changed()
    }

    /** L'app mostra o nasconde questo PC. Nascosto, resta collegato ma senza video. */
    fun show(now: Boolean) {
        if (now == visible) return
        visible = now
        video?.visible = now
        main.removeCallbacks(forget)
        if (!now) {
            send(Up.ReleaseAll)
            main.postDelayed(forget, FORGET)
        } else if (link == null) {
            reconnect()
        } else if (state == State.LIVE) {
            frames = 1
            latency = 0
            // Riaprire lo schermo fa inviare subito l'immagine aggiornata.
            send(Up.Screen(screen))
        }
    }

    /** Dopo un po' che è nascosto si lascia libero il PC; rientrando ci si ricollega. */
    private val forget = object : Runnable {
        override fun run() {
            if (job != null) main.postDelayed(this, FORGET) else link?.close()
        }
    }

    fun close() {
        closed = true
        queue.clear()
        job?.set(true)
        main.removeCallbacksAndMessages(null)
        link?.close()
        link = null
        // La vista è già stata tolta da chi chiude; il decodificatore si ferma da sé subito dopo.
        texture.release()
    }

    // File

    private val queue = ArrayList<Uri>()
    /** Trasferimento avviato a mano: metterlo a vero lo annulla. */
    private var job: AtomicBoolean? = null

    fun sendFiles(files: List<Uri>) {
        queue += files
        pump()
    }

    /** Prende in Download i file copiati sul PC o, se non ce ne sono, l'immagine copiata. */
    fun fetchFiles() = start(Status.Kind.RECEIVING) { watch ->
        val files = Link.side(address, Protocol.PULL) { s, input, answer ->
            when (answer) {
                Answer.ACCEPTED -> {
                    Transfer.receive(input, s.getOutputStream(), DownloadShelf(context.contentResolver), watch)
                    Status.Kind.SAVED
                }
                Answer.NOTHING -> Status.Kind.NOTHING_COPIED
                Answer.NO_USER -> Status.Kind.NOBODY
                else -> Status.Kind.FAILED
            }
        }
        val image = if (files == Status.Kind.NOTHING_COPIED) Clips.pull(context, address, watch) else null
        if (image.isNullOrEmpty()) files else keep(image, watch)
    }

    fun cancelTransfer() {
        queue.clear()
        job?.set(true)
    }

    fun dismissStatus() = show(null)

    /** Salva in Download ciò che è arrivato dagli appunti. */
    fun save(files: List<File>) = start(Status.Kind.RECEIVING) { watch -> keep(files, watch) }

    private fun keep(files: List<File>, watch: Watch): Status.Kind {
        val shelf = DownloadShelf(context.contentResolver)
        val total = files.sumOf { f -> f.walk().filter(File::isFile).sumOf(File::length) }
        var done = 0L
        for (root in files) {
            val name = shelf.free(root.name)
            for (f in root.walkTopDown()) {
                val path = if (f == root) name else "$name/${f.relativeTo(root).invariantSeparatorsPath}"
                if (f.isDirectory) shelf.folder(path) else shelf.file(path, f.length()) { out -> f.inputStream().use { it.copyTo(out) } }
                if (f.isFile) done += f.length()
                check(watch(done, total))
            }
        }
        return Status.Kind.SAVED
    }

    private fun pump() {
        if (job != null || state != State.LIVE || queue.isEmpty()) return
        val files = queue.toList()
        queue.clear()
        start(Status.Kind.SENDING) { watch ->
            Picked(context).use { picked ->
                val items = picked.items(files)
                Link.side(address, Protocol.PUSH) { s, input, answer ->
                    when (answer) {
                        Answer.ACCEPTED -> {
                            Transfer.send(input, s.getOutputStream().buffered(64 shl 10), items, watch)
                            Status.Kind.SENT
                        }
                        Answer.NO_USER -> Status.Kind.NOBODY
                        else -> Status.Kind.FAILED
                    }
                }
            }
        }
    }

    private fun start(kind: Status.Kind, work: (Watch) -> Status.Kind) {
        if (job != null || state != State.LIVE) return
        val stop = AtomicBoolean()
        job = stop
        show(Status(kind))
        // A schermo spento il telefono si addormenterebbe a metà.
        val awake = context.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "piri:file")
        awake.acquire(3 * 3600_000L)
        thread(name = "piri-file") {
            var last = 0f
            val outcome = runCatching {
                work { done, total ->
                    val part = if (total == 0L) 1f else (done.toDouble() / total).toFloat()
                    if (part - last >= 0.005f) {
                        last = part
                        main.post { if (job === stop) show(Status(kind, part)) }
                    }
                    !stop.get()
                }
            }.getOrDefault(Status.Kind.FAILED)
            awake.release()
            main.post {
                if (job === stop) job = null
                show(if (stop.get()) null else Status(outcome))
                pump()
            }
        }
    }

    private fun show(s: Status?) {
        if (closed) return
        status = s
        listener?.changed()
    }

    // Appunti

    fun push(content: Content, copy: Long) {
        if (state != State.LIVE) return
        if (content is Content.Text) return send(Up.Clipboard(content.text.replace("\r\n", "\n").replace("\n", "\r\n")))
        clipboard(copy) { watch -> if (Clips.push(context, address, content, watch)) Status(Status.Kind.READY) else Status(Status.Kind.TOO_BIG) }
    }

    fun pullClipboard() {
        val copy = Clips.newer()
        clipboard(copy) { watch ->
            val files = Clips.pull(context, address, watch) ?: return@clipboard null
            if (files.isEmpty()) return@clipboard Status(Status.Kind.TOO_BIG)
            main.post { Clips.received(this, files, copy) }
            Status(Status.Kind.READY, files = files)
        }
    }

    private fun clipboard(copy: Long, work: (Watch) -> Status?) {
        // I trasferimenti avviati a mano hanno la precedenza nel riquadro.
        fun tell(s: Status?) = main.post { if (job == null) show(s) }
        fun wanted() = !closed && link != null && Clips.latest == copy
        thread(name = "piri-appunti") {
            tell(Status(Status.Kind.COPYING))
            var last = 0f
            val outcome = runCatching {
                work { done, total ->
                    val part = if (total == 0L) 1f else (done.toDouble() / total).toFloat()
                    if (part - last >= 0.02f) {
                        last = part
                        tell(Status(Status.Kind.COPYING, part))
                    }
                    wanted()
                }
            }
            tell(outcome.getOrElse { if (wanted()) Status(Status.Kind.FAILED) else null })
        }
    }

    private companion object {
        val DELAYS = longArrayOf(300, 1000, 2000, 3000, 3000, 3000, 3000, 3000)
        const val FORGET = 10 * 60_000L
    }
}

/** Le sessioni aperte, anche con più PC insieme. */
object Sessions {
    val all = LinkedHashMap<String, Session>()
    val listeners = LinkedHashSet<() -> Unit>()

    fun open(context: Context, pc: Pc): Session =
        all.getOrPut(pc.key) { Session(context.applicationContext, pc) }.also { changed() }

    /** La vista che mostra la sessione va tolta prima. */
    fun close(session: Session) {
        all.values.remove(session)
        session.close()
        changed()
    }

    fun changed() = listeners.toList().forEach { it() }
}
