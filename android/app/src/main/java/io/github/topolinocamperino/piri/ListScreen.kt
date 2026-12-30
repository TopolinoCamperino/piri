package io.github.topolinocamperino.piri

import android.annotation.SuppressLint
import android.graphics.drawable.GradientDrawable
import android.text.InputType
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.ScrollView
import androidx.core.graphics.Insets
import java.util.concurrent.ConcurrentHashMap
import kotlin.concurrent.thread

/** I PC dell'account, quelli con una sessione aperta e gli aggiornamenti. */
@SuppressLint("ViewConstructor")
class ListScreen(private val activity: MainActivity) : ScrollView(activity) {
    private var pcs = Settings.pcs(activity)
    private var tailnet = Tailnet.state(activity)
    private var asking = false
    private var watching = false
    private val body = activity.column()
    private val again = Runnable { ask() }
    private val changed: () -> Unit = { post(::show) }

    init {
        isFillViewport = true
        setBackgroundColor(activity.getColor(R.color.back))
        clipToPadding = false
        body.gravity = Gravity.CENTER_HORIZONTAL
        addView(body, LayoutParams(FILL, WRAP))
        show()
    }

    fun insets(around: Insets) {
        // Su schermi larghi la colonna resta leggibile.
        val spare = ((activity.resources.displayMetrics.widthPixels - around.left - around.right - context.dp(560)) / 2).coerceAtLeast(0)
        setPadding(around.left + spare + context.dp(20), around.top + context.dp(20), around.right + spare + context.dp(20), around.bottom + context.dp(20))
    }

    /** Finché è visibile chiede ai PC chi è raggiungibile. */
    fun watch(on: Boolean) {
        if (on == watching) return
        watching = on
        removeCallbacks(again)
        if (on) {
            Sessions.listeners += changed
            show()
            ask()
        } else {
            Sessions.listeners -= changed
        }
    }

    fun networkChanged() {
        tailnet = Tailnet.state(context)
        show()
        if (watching) ask()
    }

    private fun ask() {
        removeCallbacks(again)
        tailnet = Tailnet.state(context)
        if (asking || !watching) return
        if (tailnet != Tailnet.State.READY || pcs.isEmpty()) return show()
        asking = true
        // Con una sessione aperta il PC è di certo raggiungibile. PIRI 0.4, che non sa dare l'elenco,
        // prenderebbe la domanda per un invio di file e la annoterebbe nel registro.
        val open = Sessions.all.values.filter { it.state == Session.State.LIVE && it.pc.id.isEmpty() }.map { it.pc.ip }.toSet()
        val known = pcs
        thread(name = "piri-elenco") {
            val replies = ConcurrentHashMap<String, Pcs.Reply>()
            open.forEach { replies[it] = Pcs.Reply(true, null) }
            known.filter { it.ip !in open }.map { pc ->
                thread { replies[pc.ip] = Tailnet.resolve(pc.ip)?.let(Pcs::ask) ?: Pcs.Reply(false, null) }
            }.forEach(Thread::join)
            post {
                asking = false
                // Nel frattempo può esserne stato aggiunto uno.
                val merged = Pcs.merge(pcs, replies)
                val more = merged.any { m -> known.none { it.ip == m.ip } }
                keep(merged)
                if (watching) postDelayed(again, if (more) 0 else 15_000)
            }
        }
    }

    private fun keep(list: List<Pc>) {
        if (list == pcs) return
        pcs = list
        Settings.savePcs(context, list)
        show()
    }

    private fun show() {
        body.removeAllViews()
        fun add(v: View, top: Int) = body.addView(v.sized(FILL, WRAP, top = context.dp(top)))
        add(context.label("PIRI", 28f, R.color.ink, bold = true), 0)
        val sharing = activity.shared.isNotEmpty()
        add(context.label(context.getString(if (sharing) R.string.choose_target else R.string.choose_pc), 15f, R.color.dim), 2)
        Updates.found?.let { add(update(it), 16) }
        if (tailnet != Tailnet.State.READY) add(tailscale(), 20)
        pcs.forEachIndexed { i, pc -> add(card(pc), if (i == 0) 20 else 10) }
        if (pcs.isEmpty() && tailnet == Tailnet.State.READY) add(context.label(context.getString(R.string.first_pc), 15f, R.color.dim), 28)
        add(context.action(context.getString(R.string.add_pc), strong = pcs.isEmpty()) { addDialog() }, 20)
    }

    private fun card(pc: Pc): View {
        val session = Sessions.all[pc.key] ?: Sessions.all.values.firstOrNull { it.pc.ip == pc.ip }
        val open = session != null && session.state != Session.State.ENDED
        val alive = tailnet == Tailnet.State.READY && (pc.alive || open)
        val dot = View(context).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(context.getColor(if (alive) R.color.good else R.color.dim))
            }
        }
        val name = context.label(pc.name, 17f, R.color.ink, bold = true).apply {
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
        }
        val state = when {
            open -> R.string.pc_open
            alive -> R.string.pc_alive
            pc.online -> R.string.pc_silent
            else -> R.string.pc_offline
        }
        val row = context.row(
            dot.sized(context.dp(10), context.dp(10)),
            context.column(name, context.label(context.getString(state), 13f, if (open) R.color.accent else R.color.dim))
                .sized(0, WRAP, 1f, left = context.dp(16)),
        )
        if (open) row.addView(context.action(context.getString(R.string.disconnect), strong = false) { activity.leave(session!!) })
        row.background = context.box(R.color.soft, 16, touch = true)
        row.minimumHeight = context.dp(72)
        row.setPadding(context.dp(20), context.dp(8), context.dp(10), context.dp(8))
        row.alpha = if (alive) 1f else 0.6f
        row.accessibilityDelegate = AsButton
        // Anche se sembra spento si può provare: l'elenco può essere vecchio di qualche secondo.
        row.setOnClickListener { open(session?.pc ?: pc) }
        if (!pc.alive) row.setOnLongClickListener {
            activity.dialog().setTitle(pc.name).setMessage(R.string.remove_question)
                .setNegativeButton(R.string.cancel, null)
                .setPositiveButton(R.string.remove) { _, _ -> keep(pcs.filter { it.key != pc.key }) }
                .show()
            true
        }
        return row
    }

    private fun open(pc: Pc) {
        if (tailnet == Tailnet.State.READY) activity.open(pc) else openTailscale()
    }

    private fun tailscale(): View {
        val missing = tailnet == Tailnet.State.NOT_INSTALLED
        val box = context.column(
            context.label(context.getString(if (missing) R.string.no_tailscale else R.string.tailscale_off), 15f, R.color.ink),
            context.action(context.getString(if (missing) R.string.install else R.string.open_tailscale), strong = true) { openTailscale() }
                .sized(WRAP, WRAP, top = context.dp(12)),
        )
        box.background = context.box(R.color.soft, 16)
        box.setPadding(context.dp(20), context.dp(16), context.dp(20), context.dp(16))
        return box
    }

    private fun openTailscale() {
        val app = context.packageManager.getLaunchIntentForPackage(Tailnet.APP)
        if (app != null) context.startActivity(app) else activity.browse("https://play.google.com/store/apps/details?id=${Tailnet.APP}")
    }

    private fun update(u: Update): View {
        val busy = Updates.progress
        val text = when {
            Updates.failed -> context.getString(R.string.update_failed)
            busy != null -> context.getString(R.string.updating, (busy * 100).toInt())
            else -> context.getString(R.string.update_available, u.version)
        }
        val row = context.row(context.label(text, 15f, R.color.ink).sized(0, WRAP, 1f))
        if (busy == null) row.addView(
            context.action(context.getString(if (Updates.failed) R.string.again else R.string.update), strong = true) { Updates.start(activity, changed) }
                .sized(WRAP, WRAP, left = context.dp(12)),
        )
        return row
    }

    fun refresh() = show()

    private fun addDialog() {
        val field = EditText(context).apply {
            hint = context.getString(R.string.add_hint)
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            imeOptions = EditorInfo.IME_ACTION_DONE
            setSingleLine()
        }
        val error = context.label("", 14f, R.color.bad)
        val box = context.column(
            context.label(context.getString(R.string.add_help), 14f, R.color.dim),
            field.sized(FILL, WRAP, top = context.dp(12)),
            error,
        ).apply { setPadding(context.dp(24), context.dp(12), context.dp(24), 0) }
        val dialog = activity.dialog().setTitle(R.string.add_pc).setView(box)
            .setNegativeButton(R.string.cancel, null)
            .setPositiveButton(R.string.add, null)
            .create()
        dialog.setOnShowListener {
            val ok = dialog.getButton(android.app.AlertDialog.BUTTON_POSITIVE)
            fun fail(why: Int) {
                error.setText(why)
                ok.isEnabled = true
            }
            ok.setOnClickListener {
                val host = field.text.toString().trim()
                if (host.isEmpty()) return@setOnClickListener
                ok.isEnabled = false
                error.setText(R.string.searching)
                thread {
                    val address = Tailnet.resolve(host)
                    val reply = address?.let(Pcs::ask)
                    post {
                        when {
                            address == null -> fail(R.string.add_unknown)
                            reply?.alive != true -> fail(R.string.unreachable_help)
                            else -> {
                                val ip = address.hostAddress!!
                                val mine = Pc("", if (host == ip) host else host.substringBefore('.'), ip, online = true, alive = true)
                                keep(Pcs.merge(pcs.filter { it.ip != ip } + mine, mapOf(ip to reply)))
                                dialog.dismiss()
                                activity.askNotifications()
                                ask()
                            }
                        }
                    }
                }
            }
            field.requestFocus()
            field.setOnEditorActionListener { _, _, _ -> ok.performClick() }
        }
        dialog.window?.setSoftInputMode(android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_VISIBLE)
        dialog.show()
    }
}
