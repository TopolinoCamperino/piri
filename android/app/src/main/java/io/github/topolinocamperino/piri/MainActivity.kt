package io.github.topolinocamperino.piri

import android.Manifest
import android.app.AlertDialog
import android.content.ClipData
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.WindowManager
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.activity.addCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.IntentCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import java.io.File

/** L'unica schermata: l'elenco dei PC oppure, sopra, la sessione con uno di loro. */
class MainActivity : ComponentActivity() {
    private lateinit var root: FrameLayout
    private lateinit var list: ListScreen
    private var viewer: ViewerScreen? = null
    private var started = false
    private var unwatch: () -> Unit = {}

    /** File arrivati da "Condividi", in attesa che si scelga il PC. */
    var shared: List<Uri> = emptyList()
        private set
    private var picking: Session? = null

    private val files = registerForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { picking?.sendFiles(it) }
    private val folder = registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) { it?.let { f -> picking?.sendFiles(listOf(f)) } }
    private val notifications = registerForActivityResult(ActivityResultContracts.RequestPermission()) {}

    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)
        current = this
        WindowCompat.setDecorFitsSystemWindows(window, false)
        root = FrameLayout(this)
        list = ListScreen(this)
        root.addView(list)
        setContentView(root)
        ViewCompat.setOnApplyWindowInsetsListener(root) { _, all ->
            val bars = all.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
            val cutout = all.getInsets(WindowInsetsCompat.Type.displayCutout())
            val keyboard = if (all.isVisible(WindowInsetsCompat.Type.ime())) all.getInsets(WindowInsetsCompat.Type.ime()).bottom else 0
            list.insets(bars)
            viewer?.insets(keyboard, cutout)
            WindowInsetsCompat.CONSUMED
        }
        onBackPressedDispatcher.addCallback(this) {
            val v = viewer
            when {
                v == null -> moveTaskToBack(true)
                v.panelOpen -> v.closePanel()
                // La sessione resta aperta: ci si rientra dall'elenco.
                else -> showList()
            }
        }
        unwatch = Tailnet.watch(applicationContext) { runOnUiThread { list.networkChanged() } }
        dress()
        take(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        take(intent)
    }

    private fun take(intent: Intent) {
        val got = when (intent.action) {
            Intent.ACTION_SEND -> listOfNotNull(IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java))
            Intent.ACTION_SEND_MULTIPLE -> IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
            else -> return
        }
        intent.action = null
        // Solo contenuti offerti da altre app: mai percorsi che punterebbero ai file di PIRI.
        shared = got.filter { it.scheme == "content" && it.authority != "$packageName.file" }
        showList()
        list.refresh()
    }

    override fun onStart() {
        super.onStart()
        started = true
        viewer?.session?.show(true)
        list.watch(viewer == null)
        Updates.look { list.refresh() }
    }

    override fun onStop() {
        started = false
        viewer?.session?.show(false)
        list.watch(false)
        super.onStop()
    }

    override fun onWindowFocusChanged(focused: Boolean) {
        super.onWindowFocusChanged(focused)
        Clips.focus(focused)
        if (focused) dress()
    }

    override fun onDestroy() {
        unwatch()
        list.watch(false)
        viewer?.leave()
        root.removeAllViews()
        if (current === this) current = null
        super.onDestroy()
    }

    // Passaggi tra elenco e sessioni

    fun open(pc: Pc) {
        val session = Sessions.open(this, pc)
        if (session.state == Session.State.ENDED) session.again()
        detach()
        val v = ViewerScreen(this, session)
        viewer = v
        list.watch(false)
        root.addView(v, FrameLayout.LayoutParams(FILL, FILL))
        session.show(started)
        dress()
        if (shared.isNotEmpty()) session.sendFiles(shared)
        shared = emptyList()
    }

    /** Torna all'elenco lasciando aperta la sessione. */
    fun showList() {
        viewer?.session?.show(false)
        detach()
        dress()
        list.watch(started)
    }

    /** Si disconnette. */
    fun leave(session: Session) {
        if (viewer?.session === session) showList()
        Sessions.close(session)
    }

    fun leaveAll() = showList()

    private fun detach() {
        viewer?.let {
            it.leave()
            root.removeView(it)
        }
        viewer = null
    }

    /** Durante una sessione niente barre di sistema e schermo sempre acceso. */
    private fun dress() {
        val on = viewer != null
        val bars = WindowInsetsControllerCompat(window, root)
        bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        if (on) bars.hide(WindowInsetsCompat.Type.systemBars()) else bars.show(WindowInsetsCompat.Type.systemBars())
        val light = !on && !resources.getBoolean(R.bool.dark)
        bars.isAppearanceLightStatusBars = light
        bars.isAppearanceLightNavigationBars = light
        if (on) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON) else window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        ViewCompat.requestApplyInsets(root)
    }

    // Finestre di sistema

    fun dialog() = AlertDialog.Builder(this)

    fun pickFiles(session: Session) {
        picking = session
        files.launch(arrayOf("*/*"))
    }

    fun pickFolder(session: Session) {
        picking = session
        folder.launch(null)
    }

    fun share(list: List<File>) {
        val uris = ArrayList(list.map { Clips.uri(this, it) })
        val send = if (uris.size == 1) Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, uris[0])
        else Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, uris)
        send.type = list.map { mimeOf(it.name) }.distinct().singleOrNull() ?: "*/*"
        send.clipData = ClipData.newRawUri(null, uris[0]).apply { uris.drop(1).forEach { addItem(ClipData.Item(it)) } }
        send.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        startActivity(Intent.createChooser(send, null))
    }

    fun browse(address: String) {
        runCatching { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(address))) }
    }

    /** Serve solo a mostrare che una sessione è rimasta aperta. */
    fun askNotifications() {
        if (Build.VERSION.SDK_INT >= 33) notifications.launch(Manifest.permission.POST_NOTIFICATIONS)
    }

    companion object {
        var current: MainActivity? = null
            private set
    }
}
