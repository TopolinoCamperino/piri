package io.github.topolinocamperino.piri

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Paint
import android.os.Handler
import android.os.Looper
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView

/** I tasti che la tastiera del telefono non ha: una riga che scorre, con F1-F12 e scorciatoie. */
@SuppressLint("ViewConstructor")
class KeyBar(context: Context, private val hands: Hands, private val used: () -> Unit) : LinearLayout(context) {
    private enum class Page { KEYS, FUNCTIONS, SHORTCUTS }

    private var page = Page.KEYS
    private val row = LinearLayout(context)
    private val scroll = HorizontalScrollView(context)
    private val modifiers = HashMap<Scan, TextView>()
    private val timer = Handler(Looper.getMainLooper())

    init {
        setBackgroundColor(context.getColor(R.color.night_bar))
        setPadding(context.dp(4), context.dp(4), 0, context.dp(4))
        addView(tab("Fn", R.string.function_keys, Page.FUNCTIONS))
        addView(tab("⌘", R.string.shortcuts, Page.SHORTCUTS))
        scroll.isHorizontalScrollBarEnabled = false
        scroll.addView(row)
        addView(scroll, LayoutParams(0, WRAP, 1f))
        fill()
        hands.changed = ::refresh
    }

    private fun tab(text: String, name: Int, to: Page) = key(text).apply {
        contentDescription = context.getString(name)
        tag = to
        setOnClickListener {
            page = if (page == to) Page.KEYS else to
            fill()
        }
    }

    private fun key(text: String) = context.label(text, 14f, R.color.white, bold = true).apply {
        gravity = android.view.Gravity.CENTER
        minWidth = context.dp(44)
        minHeight = context.dp(42)
        setPadding(context.dp(10), 0, context.dp(10), 0)
        background = context.box(R.color.night_key, 8, touch = true)
        accessibilityDelegate = AsButton
        layoutParams = LayoutParams(WRAP, WRAP).apply { rightMargin = context.dp(4) }
    }

    private fun fill() {
        row.removeAllViews()
        modifiers.clear()
        scroll.scrollTo(0, 0)
        for (i in 0..1) getChildAt(i).let { it.background = context.box(if (it.tag == page) R.color.accent else R.color.night_key, 8, touch = true) }
        when (page) {
            Page.KEYS -> {
                add("Esc", Keys.ESC)
                add("Tab", Keys.TAB, repeats = true)
                modifier("Ctrl", Keys.CTRL)
                modifier("Alt", Keys.ALT)
                modifier(context.getString(R.string.key_shift), Keys.SHIFT)
                modifier("Win", Keys.WIN)
                for ((t, k) in listOf("←" to Keys.LEFT, "↑" to Keys.UP, "↓" to Keys.DOWN, "→" to Keys.RIGHT)) add(t, k, repeats = true)
                add(context.getString(R.string.key_delete), Keys.DELETE, repeats = true)
                add(context.getString(R.string.key_home), Keys.HOME)
                add(context.getString(R.string.key_end), Keys.END)
                add(context.getString(R.string.key_page_up), Keys.PAGE_UP, repeats = true)
                add(context.getString(R.string.key_page_down), Keys.PAGE_DOWN, repeats = true)
                add("Ins", Keys.INSERT)
                add(context.getString(R.string.key_print), Keys.PRINT)
            }
            Page.FUNCTIONS -> for (n in 1..12) add("F$n", Keys.function(n))
            Page.SHORTCUTS -> {
                fun letter(c: Char) = hands.typist.layout.stroke(c)!!.key
                combo(R.string.copy, letter('c'), Keys.CTRL)
                combo(R.string.paste, letter('v'), Keys.CTRL)
                combo(R.string.cut, letter('x'), Keys.CTRL)
                combo(R.string.undo, letter('z'), Keys.CTRL)
                combo(R.string.select_all, letter('a'), Keys.CTRL)
                combo(R.string.save, letter('s'), Keys.CTRL)
                combo(R.string.find, letter('f'), Keys.CTRL)
                combo(R.string.next_window, Keys.TAB, Keys.ALT)
                combo(R.string.close_window, Keys.function(4), Keys.ALT)
                combo(R.string.all_windows, Keys.TAB, Keys.WIN)
                combo(R.string.show_desktop, letter('d'), Keys.WIN)
                combo(R.string.explorer, letter('e'), Keys.WIN)
                combo(R.string.task_manager, Keys.ESC, Keys.CTRL, Keys.SHIFT)
            }
        }
        refresh()
    }

    private fun add(text: String, scan: Scan, repeats: Boolean = false) {
        val view = key(text)
        val press = {
            view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
            hands.press(scan)
            used()
        }
        view.setOnClickListener { press() }
        if (repeats) repeat(view, press)
        row.addView(view)
    }

    private fun combo(name: Int, scan: Scan, vararg held: Scan) {
        val view = key(context.getString(name))
        view.setOnClickListener {
            view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
            hands.typist.press(scan, held.toList())
            used()
        }
        row.addView(view)
    }

    private fun modifier(text: String, scan: Scan) {
        val view = key(text)
        view.setOnClickListener {
            view.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
            hands.toggle(scan)
            used()
        }
        modifiers[scan] = view
        row.addView(view)
    }

    private fun refresh() {
        for ((scan, view) in modifiers) {
            val hold = hands.hold(scan)
            view.background = context.box(
                when (hold) {
                    Hands.Hold.NO -> R.color.night_key
                    Hands.Hold.ONCE -> R.color.accent_soft
                    Hands.Hold.LOCKED -> R.color.accent
                },
                8, touch = true,
            )
            view.isSelected = hold != Hands.Hold.NO
            // Sottolineato: resta premuto finché non lo si tocca di nuovo.
            view.paintFlags = if (hold == Hands.Hold.LOCKED) view.paintFlags or Paint.UNDERLINE_TEXT_FLAG else view.paintFlags and Paint.UNDERLINE_TEXT_FLAG.inv()
        }
    }

    /** Tenendo il dito sul tasto si ripete, come su una tastiera vera. */
    @SuppressLint("ClickableViewAccessibility")
    private fun repeat(view: View, press: () -> Unit) {
        val again = object : Runnable {
            override fun run() {
                press()
                timer.postDelayed(this, 45)
            }
        }
        view.setOnLongClickListener {
            again.run()
            true
        }
        view.setOnTouchListener { _, e ->
            if (e.actionMasked == MotionEvent.ACTION_UP || e.actionMasked == MotionEvent.ACTION_CANCEL) timer.removeCallbacks(again)
            false
        }
        view.addOnAttachStateChangeListener(object : OnAttachStateChangeListener {
            override fun onViewAttachedToWindow(v: View) {}
            override fun onViewDetachedFromWindow(v: View) = timer.removeCallbacks(again)
        })
    }
}
