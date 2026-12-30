package io.github.topolinocamperino.piri

import android.annotation.SuppressLint
import android.content.ClipDescription
import android.text.TextUtils
import android.view.DragEvent
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.widget.FrameLayout
import android.widget.GridLayout
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.SeekBar
import android.widget.TextView
import androidx.core.graphics.Insets
import androidx.core.view.doOnNextLayout
import kotlin.math.hypot
import kotlin.math.roundToInt

/** La sessione con un PC: schermo, pulsante mobile con i comandi, tasti e avvisi. */
@SuppressLint("ViewConstructor")
class ViewerScreen(private val activity: MainActivity, val session: Session) : FrameLayout(activity), Session.Listener {
    private val remote = RemoteView(activity, session, ::keyboard)
    private val keys = KeyBar(activity, remote.hands) { remote.resetTyping() }
    private val typeButton = activity.icon(R.drawable.ic_keyboard, R.color.white)
    private val handle = LinearLayout(activity)
    private val panel = FrameLayout(activity)
    private val message = LinearLayout(activity)
    private val card = LinearLayout(activity)
    private var typing = false
    private var pinned = false
    private var safe = Insets.NONE

    init {
        setBackgroundColor(activity.getColor(R.color.night))
        val column = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
        val stage = FrameLayout(activity)
        stage.addView(remote, LayoutParams(FILL, FILL))
        stage.addView(message, LayoutParams(FILL, FILL))
        stage.addView(card, LayoutParams(FILL, WRAP, Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL))
        column.addView(stage, LinearLayout.LayoutParams(FILL, 0, 1f))
        column.addView(keys, LinearLayout.LayoutParams(FILL, WRAP))
        addView(column, LayoutParams(FILL, FILL))
        prepareHandle()
        panel.setBackgroundColor(activity.getColor(R.color.scrim))
        panel.setOnClickListener { closePanel() }
        panel.visibility = View.GONE
        addView(panel, LayoutParams(FILL, FILL))
        message.orientation = LinearLayout.VERTICAL
        message.gravity = Gravity.CENTER
        message.setBackgroundColor(activity.getColor(R.color.scrim))
        message.isClickable = true
        card.gravity = Gravity.CENTER_VERTICAL
        card.isClickable = true
        keys.visibility = View.GONE
        acceptDrops()
        session.listener = this
        changed()
        remote.requestFocus()
    }

    // Tastiera

    fun keyboard(open: Boolean) {
        closePanel()
        if (open) remote.showKeyboard() else {
            pinned = false
            remote.hideKeyboard()
            bar()
        }
    }

    private fun bar() {
        val show = typing || pinned
        if (show == (keys.visibility == View.VISIBLE)) return
        keys.visibility = if (show) View.VISIBLE else View.GONE
        if (!show) remote.hands.drop()
    }

    /** Spazio occupato da tastiera, tacche e barre di sistema. */
    fun insets(keyboard: Int, around: Insets) {
        typing = keyboard > 0
        typeButton.background = context.box(if (typing) R.color.accent else R.color.night_handle, 24, touch = true)
        safe = around
        setPadding(0, 0, 0, keyboard)
        keys.setPadding(context.dp(4) + around.left, context.dp(4), around.right, context.dp(4))
        bar()
    }

    // Pulsanti mobili: comandi e, subito sotto, tastiera

    private var atLeft = false
    private var level = 0.5f
    private var moving = false

    private fun prepareHandle() {
        handle.orientation = LinearLayout.VERTICAL
        handle.alpha = 0.65f
        val size = context.dp(46)
        handle.addView(floating(context.icon(R.drawable.ic_menu, R.color.white), R.string.controls, ::openPanel), size, size)
        handle.addView(floating(typeButton, R.string.keyboard) { keyboard(!typing) }.sized(size, size, top = context.dp(8)))
        addView(handle, LayoutParams(WRAP, WRAP, Gravity.TOP or Gravity.LEFT))
    }

    /** Si tocca, oppure si trascina insieme all'altro. */
    @SuppressLint("ClickableViewAccessibility")
    private fun floating(button: View, name: Int, click: () -> Unit): View {
        button.background = context.box(R.color.night_handle, 24, touch = true)
        button.setPadding(context.dp(11), context.dp(11), context.dp(11), context.dp(11))
        button.contentDescription = context.getString(name)
        button.accessibilityDelegate = AsButton
        button.setOnClickListener { click() }
        val slop = ViewConfiguration.get(context).scaledTouchSlop
        var (x, y) = 0f to 0f
        button.setOnTouchListener { v, e ->
            val dragged = moving
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    x = e.rawX - handle.translationX
                    y = e.rawY - handle.translationY
                }
                MotionEvent.ACTION_MOVE -> {
                    val (tx, ty) = e.rawX - x to e.rawY - y
                    if (moving || hypot(tx - handle.translationX, ty - handle.translationY) > slop) {
                        moving = true
                        v.isPressed = false
                        handle.animate().cancel()
                        handle.translationX = tx
                        handle.translationY = ty
                    }
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> if (moving) {
                    moving = false
                    atLeft = handle.translationX + handle.width / 2 < width / 2
                    level = (handle.translationY + handle.height / 2) / height
                    settle()
                }
            }
            dragged || moving
        }
        return button
    }

    /**
     * Lasciati, i pulsanti vanno al bordo più vicino: lì coprono meno. La tastiera li spinge in su,
     * e chiudendola tornano dov'erano.
     */
    private fun settle() {
        if (handle.width == 0 || moving) return
        val gap = context.dp(8).toFloat()
        val x = if (atLeft) safe.left + gap else width - safe.right - gap - handle.width
        val bar = if (keys.visibility == View.VISIBLE) keys.height else 0
        val low = (height - paddingBottom - bar - handle.height - gap).coerceAtLeast(gap)
        val y = (level * height - handle.height / 2).coerceIn((safe.top + gap).coerceAtMost(low), low)
        handle.animate().translationX(x).translationY(y).setDuration(150).start()
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        super.onLayout(changed, l, t, r, b)
        post(::settle)
    }

    // Comandi

    val panelOpen get() = panel.visibility == View.VISIBLE

    fun closePanel() {
        panel.visibility = View.GONE
        panel.removeAllViews()
    }

    private fun openPanel() {
        panel.removeAllViews()
        val grid = GridLayout(context).apply { columnCount = 4 }
        fun tool(icon: Int, name: Int, on: Boolean = false, click: () -> Unit) {
            val text = context.label(context.getString(name), 12f, R.color.white).apply {
                gravity = Gravity.CENTER_HORIZONTAL
                setLines(2)
            }
            val cell = context.column(
                context.icon(icon, R.color.white).apply {
                    background = context.box(if (on) R.color.accent else R.color.night_key, 16)
                    setPadding(context.dp(12), context.dp(12), context.dp(12), context.dp(12))
                }.sized(context.dp(48), context.dp(48)),
                text.sized(FILL, WRAP, top = context.dp(6)),
            )
            cell.gravity = Gravity.CENTER_HORIZONTAL
            cell.background = context.box(R.color.clear, 16, touch = true)
            cell.setPadding(0, context.dp(6), 0, context.dp(2))
            cell.accessibilityDelegate = AsButton
            cell.setOnClickListener {
                closePanel()
                click()
            }
            grid.addView(cell, GridLayout.LayoutParams(GridLayout.spec(GridLayout.UNDEFINED), GridLayout.spec(GridLayout.UNDEFINED, 1f)).apply { width = 0 })
        }
        tool(R.drawable.ic_keyboard, R.string.keyboard, typing) { keyboard(!typing) }
        tool(R.drawable.ic_keys, R.string.keys_only, pinned) { pinned = !pinned; bar() }
        tool(R.drawable.ic_touch, R.string.direct_touch, !remote.touchpad) { remote.touchpad = !remote.touchpad }
        tool(R.drawable.ic_zoom, if (remote.filled) R.string.fit else R.string.fill) { remote.toggleFill() }
        tool(R.drawable.ic_send, R.string.send_files) { chooseFiles() }
        tool(R.drawable.ic_fetch, R.string.fetch_files) { session.fetchFiles() }
        tool(R.drawable.ic_pcs, R.string.other_pcs) { activity.showList() }
        tool(R.drawable.ic_options, R.string.options) { options() }

        val sheet = context.column(title(), grid.sized(FILL, WRAP, top = context.dp(8)))
        if (session.screens > 1) sheet.addView(screens(), 1)
        sheet.background = context.box(R.color.night_bar, 24)
        sheet.setPadding(context.dp(14), context.dp(14), context.dp(14), context.dp(10))
        sheet.isClickable = true
        val scroll = android.widget.ScrollView(context).apply { addView(sheet) }
        val wide = context.dp(440).coerceAtMost(width - safe.left - safe.right - context.dp(16))
        panel.addView(scroll, LayoutParams(wide, WRAP, Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL).apply {
            bottomMargin = safe.bottom + context.dp(8)
            topMargin = safe.top + context.dp(8)
        })
        panel.visibility = View.VISIBLE
        scroll.translationY = context.dp(40).toFloat()
        scroll.animate().translationY(0f).setDuration(120).start()
    }

    private fun title(): View {
        val delay = if (session.latency > 0) "  ·  ${session.latency} ms" else ""
        val name = context.label(session.pc.name + delay, 16f, R.color.white, bold = true).apply {
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            setPadding(context.dp(8), 0, context.dp(8), 0)
        }
        return context.row(name.sized(0, WRAP, 1f), context.action(context.getString(R.string.disconnect), strong = false, dark = true) { activity.leave(session) })
    }

    private fun screens(): View {
        val row = context.row()
        for (i in 0 until session.screens) {
            row.addView(context.action(context.getString(R.string.screen_n, i + 1), strong = i == session.screen, dark = true) {
                session.send(Up.Screen(i))
                closePanel()
            }.apply { setPadding(0, 0, 0, 0) }.sized(0, WRAP, 1f, left = if (i == 0) 0 else context.dp(6)))
        }
        return row.sized(FILL, WRAP, top = context.dp(12))
    }

    private fun chooseFiles() = activity.dialog()
        .setTitle(context.getString(R.string.send_to, session.pc.name))
        .setItems(arrayOf(context.getString(R.string.files), context.getString(R.string.folder))) { _, which ->
            if (which == 0) activity.pickFiles(session) else activity.pickFolder(session)
        }.show()

    private fun options() {
        val speed = SeekBar(context).apply {
            max = 20
            progress = ((remote.speed - 0.4f) * 10).roundToInt()
            setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
                override fun onProgressChanged(bar: SeekBar, value: Int, user: Boolean) {
                    remote.speed = 0.4f + value / 10f
                    Settings.saveSpeed(context, remote.speed)
                }
                override fun onStartTrackingTouch(bar: SeekBar) {}
                override fun onStopTrackingTouch(bar: SeekBar) {}
            })
        }
        val layouts = android.widget.RadioGroup(context)
        for ((name, layout) in listOf(R.string.layout_it to Layout.ITALIAN, R.string.layout_us to Layout.US)) {
            layouts.addView(android.widget.RadioButton(context).apply {
                id = layout.id
                setText(name)
                minHeight = context.dp(48)
            })
        }
        layouts.check(remote.hands.typist.layout.id)
        layouts.setOnCheckedChangeListener { _, id ->
            val layout = if (id == Layout.ITALIAN.id) Layout.ITALIAN else Layout.US
            Settings.saveLayout(context, layout === Layout.ITALIAN)
            remote.hands.typist.layout = layout
            Sessions.all.values.forEach { it.send(Up.Layout(layout.id)) }
        }
        val body = context.column(
            context.label(context.getString(R.string.pointer_speed), 14f, R.color.dim),
            speed.sized(FILL, context.dp(48)),
            context.label(context.getString(R.string.pc_layout), 14f, R.color.dim).sized(WRAP, WRAP, top = context.dp(8)),
            layouts,
        ).apply { setPadding(context.dp(24), context.dp(16), context.dp(24), 0) }
        activity.dialog().setTitle(R.string.options).setView(body)
            .setPositiveButton(R.string.close, null)
            .setNeutralButton(R.string.gestures) { _, _ -> guide() }
            .show()
    }

    fun guide() {
        Settings.saveGuided(context)
        activity.dialog().setTitle(R.string.gestures)
            .setMessage(if (remote.touchpad) R.string.guide_touchpad else R.string.guide_direct)
            .setPositiveButton(R.string.close, null)
            .show()
    }

    // File trascinati da un'altra app a schermo diviso

    private fun acceptDrops() = setOnDragListener { _, e ->
        when (e.action) {
            DragEvent.ACTION_DRAG_STARTED -> e.clipDescription?.hasMimeType(ClipDescription.MIMETYPE_TEXT_PLAIN) != true
            DragEvent.ACTION_DROP -> {
                val clip = e.clipData
                val files = (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }
                // Il permesso di leggerli dura quanto la schermata.
                if (files.isNotEmpty() && activity.requestDragAndDropPermissions(e) != null) session.sendFiles(files)
                files.isNotEmpty()
            }
            else -> true
        }
    }

    // Avvisi

    override fun picture() = remote.resized()
    override fun cursor() = remote.pointerChanged()

    override fun changed() {
        val live = session.state == Session.State.LIVE && session.drawn
        if (live != (handle.visibility == View.VISIBLE)) {
            handle.visibility = if (live) View.VISIBLE else View.GONE
            handle.doOnNextLayout { post(::settle) }
        }
        // Con il cambio di rete resta l'ultima immagine, velata.
        tell(if (live) null else session.state to session.end)
        showStatus(if (session.state == Session.State.LIVE) session.status else null)
        if (live && !Settings.guided(context)) guide()
    }

    private var told: Any? = Unit

    private fun tell(what: Pair<Session.State, End>?) {
        if (what == told) return
        told = what
        message.removeAllViews()
        message.visibility = if (what == null) View.GONE else View.VISIBLE
        if (what == null) return
        val name = session.pc.name
        val (state, end) = what
        val ended = state == Session.State.ENDED
        if (ended) {
            closePanel()
            keyboard(false)
        } else {
            message.addView(ProgressBar(context))
        }
        fun line(text: String, size: Float, color: Int) = message.addView(context.label(text, size, color).apply {
            gravity = Gravity.CENTER
            setPadding(context.dp(32), context.dp(12), context.dp(32), 0)
        })
        line(
            when {
                state == Session.State.RECONNECTING -> context.getString(R.string.reconnecting, name)
                !ended -> context.getString(R.string.connecting, name)
                end == End.UNREACHABLE -> context.getString(R.string.unreachable, name)
                end == End.REFUSED -> context.getString(R.string.refused)
                end == End.BUSY -> context.getString(R.string.busy, name)
                end == End.VERSION -> context.getString(R.string.version)
                else -> context.getString(R.string.ended)
            },
            17f, R.color.white,
        )
        if (ended && end == End.UNREACHABLE) line(context.getString(R.string.unreachable_help), 14f, R.color.night_dim)
        val buttons = context.row(context.action(context.getString(R.string.close), strong = false, dark = true) { activity.leave(session) })
        if (ended) buttons.addView(context.action(context.getString(R.string.again), strong = true) { session.again() }.sized(WRAP, WRAP, left = context.dp(10)))
        message.addView(buttons.sized(WRAP, WRAP, top = context.dp(24)))
    }

    private var statusShown: Status.Kind? = null
    private var statusText: TextView? = null
    private var statusBar: ProgressBar? = null
    private val hideStatus = Runnable { session.dismissStatus() }

    private fun showStatus(s: Status?) {
        if (s == null) {
            card.visibility = View.GONE
            statusShown = null
            return
        }
        if (s.kind != statusShown || !s.running) buildStatus(s)
        statusBar?.progress = (s.progress * 100).roundToInt()
        statusText?.text = statusLine(s)
    }

    private fun statusLine(s: Status): String {
        val part = " ${(s.progress * 100).roundToInt()}%"
        return when (s.kind) {
            Status.Kind.SENDING -> context.getString(R.string.sending) + part
            Status.Kind.RECEIVING -> context.getString(R.string.receiving) + part
            Status.Kind.COPYING -> context.getString(R.string.copying) + part
            Status.Kind.SENT -> context.getString(R.string.sent)
            Status.Kind.SAVED -> context.getString(R.string.saved)
            Status.Kind.FAILED -> context.getString(R.string.failed)
            Status.Kind.NOTHING_COPIED -> context.getString(R.string.nothing_copied)
            Status.Kind.NOBODY -> context.getString(R.string.nobody)
            Status.Kind.READY -> context.getString(if (s.files.isEmpty()) R.string.clipboard_ready else R.string.clipboard_arrived)
            Status.Kind.TOO_BIG -> context.getString(R.string.too_big)
            Status.Kind.OFFERED -> context.getString(R.string.offered)
        }
    }

    private fun buildStatus(s: Status) {
        // Lo stato arriva anche con altri cambiamenti: il conto alla rovescia non deve ripartire.
        if (s === card.tag && card.visibility == View.VISIBLE) return
        card.tag = s
        removeCallbacks(hideStatus)
        card.removeAllViews()
        statusShown = s.kind
        val text = context.label("", 14f, R.color.white).also { statusText = it }
        val body = context.column(text)
        statusBar = null
        if (s.running) {
            val bar = ProgressBar(context, null, android.R.attr.progressBarStyleHorizontal)
            statusBar = bar
            body.addView(bar.sized(FILL, context.dp(12), top = context.dp(4)))
        }
        val inside = context.row(body.sized(0, WRAP, 1f))
        inside.background = context.box(R.color.night_bar, 16)
        inside.setPadding(context.dp(16), context.dp(8), context.dp(8), context.dp(8))
        inside.minimumHeight = context.dp(56)
        fun button(name: Int, strong: Boolean, click: () -> Unit) =
            inside.addView(context.action(context.getString(name), strong, dark = true, click).sized(WRAP, WRAP, left = context.dp(8)))
        when {
            s.kind == Status.Kind.OFFERED -> button(R.string.get, true) { session.pullClipboard() }
            s.kind == Status.Kind.SENDING || s.kind == Status.Kind.RECEIVING -> button(R.string.cancel, false) { session.cancelTransfer() }
            s.kind == Status.Kind.READY && s.files.isNotEmpty() -> {
                val plain = s.files.filter { it.isFile }
                if (plain.isNotEmpty()) button(R.string.share, false) { activity.share(plain) }
                button(R.string.save_here, true) { session.save(s.files) }
            }
        }
        if (!s.running) postDelayed(hideStatus, if (inside.childCount > 1) 12_000 else 5_000)
        card.setPadding(context.dp(12) + safe.left, 0, context.dp(12) + safe.right, context.dp(12) + safe.bottom)
        card.addView(inside, LinearLayout.LayoutParams(FILL, WRAP))
        card.visibility = View.VISIBLE
    }

    /** Da chiamare prima di toglierla dallo schermo. */
    fun leave() {
        removeCallbacks(hideStatus)
        remote.hands.drop()
        remote.hideKeyboard()
        session.listener = null
    }
}
