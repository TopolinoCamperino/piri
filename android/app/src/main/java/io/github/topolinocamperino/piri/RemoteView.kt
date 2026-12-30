package io.github.topolinocamperino.piri

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Rect
import android.graphics.SurfaceTexture
import android.text.Editable
import android.text.InputType
import android.view.HapticFeedbackConstants
import android.view.InputDevice
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.PointerIcon
import android.view.TextureView
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.hypot
import kotlin.math.roundToInt

/** Lo schermo del PC: video, puntatore, gesti, mouse e tastiera. */
class RemoteView(context: Context, private val session: Session, private val keyboard: (Boolean) -> Unit) :
    FrameLayout(context), Gestures.Target, TextureView.SurfaceTextureListener {

    private val density = resources.displayMetrics.density
    private val viewport = Viewport()
    private val gestures = Gestures(density, this)
    private val picture = TextureView(context)
    private val arrow = Pointer(context)
    val hands = Hands(Typist(Settings.layout(context), session::send), session::send)

    var touchpad = Settings.touchpad(context)
        set(value) {
            field = value
            Settings.saveTouchpad(context, value)
            place()
        }
    var speed = Settings.speed(context)

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        defaultFocusHighlightEnabled = false
        picture.isOpaque = false
        picture.surfaceTextureListener = this
        picture.setSurfaceTexture(session.texture)
        addView(picture, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        addView(arrow, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT))
        resized()
    }

    // Inquadratura

    fun resized() {
        viewport.picture(session.width, session.height)
        place()
    }

    override fun onSizeChanged(w: Int, h: Int, oldW: Int, oldH: Int) {
        super.onSizeChanged(w, h, oldW, oldH)
        viewport.resize(w.toFloat(), h.toFloat())
        // Il gesto "indietro" ruberebbe i movimenti che partono dal bordo.
        systemGestureExclusionRects = listOf(Rect(0, 0, w, h))
        viewport.follow(session.x, session.y)
        place()
    }

    private fun place() {
        if (!viewport.ready || width == 0 || height == 0) return
        val m = Matrix()
        m.setScale(viewport.shownWidth / width, viewport.shownHeight / height)
        m.postTranslate(viewport.left, viewport.top)
        picture.setTransform(m)
        picture.invalidate()
        arrow.invalidate()
    }

    fun toggleFill() {
        viewport.toggleFill(viewport.left + session.x * viewport.shownWidth, viewport.top + session.y * viewport.shownHeight)
        place()
    }

    val filled get() = viewport.zoom > 1.01f

    fun pointerChanged() {
        arrow.invalidate()
        pointerIcon = PointerIcon.getSystemIcon(context, ICONS.getOrElse(session.pointer) { PointerIcon.TYPE_ARROW })
    }

    // La texture resta della sessione, che continua a disegnarci.
    override fun onSurfaceTextureAvailable(s: SurfaceTexture, w: Int, h: Int) = place()
    override fun onSurfaceTextureSizeChanged(s: SurfaceTexture, w: Int, h: Int) = place()
    override fun onSurfaceTextureUpdated(s: SurfaceTexture) {}
    override fun onSurfaceTextureDestroyed(s: SurfaceTexture) = false

    // Puntatore

    private fun point(x: Float, y: Float) {
        session.x = x.coerceIn(0f, 1f)
        session.y = y.coerceIn(0f, 1f)
        session.send(Up.Move((session.x * 65535).roundToInt(), (session.y * 65535).roundToInt()))
        arrow.invalidate()
    }

    private fun pointAt(x: Float, y: Float) = viewport.toPicture(x, y).let { (px, py) -> point(px, py) }

    /** Lento è preciso, veloce attraversa lo schermo. */
    private fun nudge(dx: Float, dy: Float, ms: Long) {
        val pace = hypot(dx, dy) / density / ms
        val gain = speed * (0.8f + pace.coerceAtMost(3f) * 0.8f)
        point(session.x + dx * gain / viewport.shownWidth, session.y + dy * gain / viewport.shownHeight)
        viewport.follow(session.x, session.y)
        place()
    }

    private var tapX = 0f
    private var tapY = 0f
    private var tapTime = 0L

    override fun touched() {
        flying = null
        arrow.mouse = false
        scrolling = false
    }

    override fun tapped(button: Int, x: Float, y: Float) {
        if (!touchpad) {
            // Il secondo tocco di un doppio clic non cade mai nello stesso punto: Windows lo vuole vicino.
            val now = System.currentTimeMillis()
            val again = button == 0 && now - tapTime < 450 && hypot(x - tapX, y - tapY) < 28 * density
            if (!again) {
                tapX = x
                tapY = y
            }
            tapTime = now
            pointAt(tapX, tapY)
        }
        if (button != 0) performHapticFeedback(HapticFeedbackConstants.CONTEXT_CLICK)
        press(button, true)
        press(button, false)
    }

    fun press(button: Int, down: Boolean) {
        if (down) {
            resetTyping()
            hands.hold()
        }
        session.send(Up.Button(button, down))
        if (!down) hands.release()
    }

    override fun moved(x: Float, y: Float, dx: Float, dy: Float, ms: Long) {
        if (touchpad) return nudge(dx, dy, ms)
        aim(x - dx, y - dy)
        slide(dx, dy)
    }

    override fun moveEnded(vx: Float, vy: Float) {
        if (!touchpad) coast(vx, vy, false)
    }

    override fun held() {
        performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
    }

    override fun dragStarted(x: Float, y: Float) {
        if (!touchpad) pointAt(x, y)
        press(0, true)
    }

    override fun dragged(x: Float, y: Float, dx: Float, dy: Float, ms: Long) {
        if (touchpad) return nudge(dx, dy, ms)
        pointAt(x, y)
        viewport.follow(session.x, session.y)
        place()
    }

    override fun dragEnded() = press(0, false)

    // Scorrimento e ingrandimento

    private var scrolling = false
    private var wheelX = 0f
    private var wheelY = 0f
    private var flying: Runnable? = null

    /** Nel tocco diretto scorre ciò che si trovava sotto il dito all'inizio. */
    private fun aim(x: Float, y: Float) {
        if (!scrolling && !touchpad) pointAt(x, y)
        scrolling = true
    }

    /** Il contenuto segue il dito; uno scatto di rotella (120) ogni 40 dp. */
    private fun slide(dx: Float, dy: Float) {
        wheelX -= dx / density * 3
        wheelY += dy / density * 3
        // Passi troppo piccoli confondono i programmi più vecchi.
        val (sx, sy) = (wheelX / STEP).toInt() * STEP to (wheelY / STEP).toInt() * STEP
        if (sx == 0 && sy == 0) return
        wheelX -= sx
        wheelY -= sy
        session.send(Up.Wheel(sx.coerceIn(-30000, 30000), sy.coerceIn(-30000, 30000)))
    }

    /** Nel tocco diretto un dito già scorre: con due ci si sposta sull'immagine ingrandita. */
    private val panning get() = !touchpad && filled

    override fun scrolled(x: Float, y: Float, dx: Float, dy: Float) {
        if (panning) {
            viewport.pan(dx, dy)
            return place()
        }
        aim(x, y)
        slide(dx, dy)
    }

    override fun scrollEnded(vx: Float, vy: Float) = coast(vx, vy, panning)

    /** Alzate le dita, continua rallentando. */
    private fun coast(vx: Float, vy: Float, pan: Boolean) {
        if (hypot(vx, vy) < 250 * density) return
        var (sx, sy) = vx to vy
        var last = System.nanoTime()
        flying = object : Runnable {
            override fun run() {
                if (flying !== this) return
                val now = System.nanoTime()
                val s = (now - last) / 1e9f
                last = now
                if (pan) {
                    viewport.pan(sx * s, sy * s)
                    place()
                } else {
                    slide(sx * s, sy * s)
                }
                val slower = exp(-s * 3.2f)
                sx *= slower
                sy *= slower
                if (abs(sx) + abs(sy) > 40 * density) postOnAnimation(this) else flying = null
            }
        }.also(::postOnAnimation)
    }

    override fun pinched(factor: Float, x: Float, y: Float, dx: Float, dy: Float) {
        viewport.pan(dx, dy)
        viewport.zoomBy(factor, x, y)
        place()
    }

    override fun swiped(up: Boolean) = keyboard(up)

    // Dita, penna e mouse collegati al telefono

    override fun onInterceptTouchEvent(e: MotionEvent) = true

    @Suppress("ClickableViewAccessibility")
    override fun onTouchEvent(e: MotionEvent): Boolean {
        if (!viewport.ready) return true
        if (e.isFromSource(InputDevice.SOURCE_MOUSE)) {
            // I pulsanti arrivano a parte, in onGenericMotionEvent.
            mouse(e)
        } else {
            gestures.touch(e)
        }
        return true
    }

    override fun onGenericMotionEvent(e: MotionEvent): Boolean {
        if (!viewport.ready || !e.isFromSource(InputDevice.SOURCE_CLASS_POINTER)) return super.onGenericMotionEvent(e)
        when (e.actionMasked) {
            MotionEvent.ACTION_HOVER_MOVE -> mouse(e)
            MotionEvent.ACTION_SCROLL -> session.send(
                Up.Wheel((e.getAxisValue(MotionEvent.AXIS_HSCROLL) * 120).roundToInt(), (e.getAxisValue(MotionEvent.AXIS_VSCROLL) * 120).roundToInt()),
            )
            MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.ACTION_BUTTON_RELEASE -> {
                val id = BUTTONS.indexOf(e.actionButton)
                if (id < 0) return false
                mouse(e)
                press(id, e.actionMasked == MotionEvent.ACTION_BUTTON_PRESS)
            }
            else -> return super.onGenericMotionEvent(e)
        }
        return true
    }

    private fun mouse(e: MotionEvent) {
        arrow.mouse = true
        pointAt(e.x, e.y)
    }

    // Tastiera collegata al telefono

    override fun onKeyPreIme(code: Int, e: KeyEvent): Boolean = physical(e) || super.onKeyPreIme(code, e)

    /** I tasti volume e "indietro" del telefono restano al telefono. */
    private fun physical(e: KeyEvent): Boolean {
        val device = e.device ?: return false
        if (e.isFromSource(InputDevice.SOURCE_MOUSE)) return e.keyCode == KeyEvent.KEYCODE_BACK
        if (!device.isExternal || device.keyboardType != InputDevice.KEYBOARD_TYPE_ALPHABETIC) return false
        val scan = Keys.fromLinux(e.scanCode) ?: return false
        if (e.action == KeyEvent.ACTION_MULTIPLE) return false
        session.send(Up.Key(scan.code, scan.ext, e.action == KeyEvent.ACTION_DOWN))
        return true
    }

    /** Tasti senza codice fisico: li mandano alcune tastiere sullo schermo e i programmi di automazione. */
    override fun onKeyDown(code: Int, e: KeyEvent): Boolean {
        val key = KEYS[code]
        when {
            key != null -> {
                hands.press(key)
                resetTyping()
            }
            e.unicodeChar != 0 && e.unicodeChar and KeyCharacterMap.COMBINING_ACCENT == 0 ->
                hands.type(String(Character.toChars(e.unicodeChar)))
            else -> return super.onKeyDown(code, e)
        }
        return true
    }

    // Tastiera sullo schermo

    private val input = context.getSystemService(InputMethodManager::class.java)
    private val echo = Echo({ n -> repeat(n) { hands.press(Keys.BACKSPACE) } }, { hands.type(it) })
    private var typed: Editable? = null

    fun showKeyboard() {
        requestFocus()
        input.showSoftInput(this, 0)
    }

    fun hideKeyboard() {
        input.hideSoftInputFromWindow(windowToken, 0)
    }

    /** Il cursore sul PC può essere altrove: non si corregge più ciò che è già stato scritto. */
    fun resetTyping() {
        if (typed.isNullOrEmpty()) return
        typed?.clear()
        echo.forget()
        post { input.restartInput(this) }
    }

    override fun onCheckIsTextEditor() = true

    override fun onCreateInputConnection(info: EditorInfo): InputConnection {
        info.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS or InputType.TYPE_TEXT_FLAG_MULTI_LINE
        info.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING or EditorInfo.IME_ACTION_NONE
        info.initialSelStart = 0
        info.initialSelEnd = 0
        echo.forget()
        return Connection().also { typed = it.editable }
    }

    private inner class Connection : BaseInputConnection(this@RemoteView, true) {
        private var depth = 0

        private fun sync() {
            val text = editable ?: return
            if (depth > 0 || text !== typed) return
            val plain = hands.idle
            echo.update(text.toString())
            input.updateSelection(
                this@RemoteView, android.text.Selection.getSelectionStart(text), android.text.Selection.getSelectionEnd(text),
                getComposingSpanStart(text), getComposingSpanEnd(text),
            )
            // Dopo un Invio, una scorciatoia o molto testo si ricomincia da capo.
            val long = text.length > 500 && getComposingSpanStart(text) < 0
            if (!plain || long || text.endsWith("\n")) resetTyping()
        }

        private inline fun edit(change: () -> Boolean): Boolean = change().also { sync() }

        override fun beginBatchEdit(): Boolean {
            depth++
            return true
        }
        override fun endBatchEdit(): Boolean {
            if (depth > 0) depth--
            sync()
            return depth > 0
        }
        override fun commitText(text: CharSequence, cursor: Int) = edit { super.commitText(text, cursor) }
        override fun setComposingText(text: CharSequence, cursor: Int) = edit { super.setComposingText(text, cursor) }
        override fun finishComposingText() = edit { super.finishComposingText() }
        override fun deleteSurroundingText(before: Int, after: Int): Boolean {
            // Le cancellazioni oltre il testo che conosciamo vanno comunque al PC.
            val known = editable?.let { android.text.Selection.getSelectionStart(it) } ?: 0
            edit { super.deleteSurroundingText(before, after) }
            repeat(before - known) { hands.press(Keys.BACKSPACE) }
            return true
        }
        override fun performEditorAction(action: Int): Boolean {
            hands.press(Keys.ENTER)
            resetTyping()
            return true
        }
        override fun sendKeyEvent(e: KeyEvent): Boolean {
            if (e.action != KeyEvent.ACTION_DOWN) return true
            val known = editable?.let { android.text.Selection.getSelectionStart(it) } ?: 0
            if (e.keyCode == KeyEvent.KEYCODE_DEL && known > 0 && hands.idle) return edit { super.deleteSurroundingTextInCodePoints(1, 0) }
            val key = KEYS[e.keyCode]
            if (key == null) return e.unicodeChar == 0 || commitText(String(Character.toChars(e.unicodeChar)), 1)
            hands.press(key)
            resetTyping()
            return true
        }
    }

    /** La freccia che si vede quando a muoverla è il dito. */
    private inner class Pointer(context: Context) : View(context) {
        var mouse = false
            set(value) {
                if (field != value) invalidate()
                field = value
            }
        private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.WHITE }
        private val edge = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.BLACK
            style = Paint.Style.STROKE
            strokeWidth = 1.4f
            strokeJoin = Paint.Join.ROUND
        }
        private val thick = Paint(edge).apply { strokeWidth = 4.4f; strokeCap = Paint.Cap.ROUND }
        private val thin = Paint(thick).apply { strokeWidth = 2f; color = Color.WHITE }

        override fun onDraw(c: Canvas) {
            if (!touchpad || mouse || !viewport.ready || !session.drawn) return
            c.translate(viewport.left + session.x * viewport.shownWidth, viewport.top + session.y * viewport.shownHeight)
            c.scale(density, density)
            val shape = SHAPES[session.pointer]
            if (shape == null) {
                c.drawPath(ARROW, fill)
                c.drawPath(ARROW, edge)
            } else {
                if (session.pointer in 5..6) c.rotate(if (session.pointer == 5) 45f else -45f)
                c.drawPath(shape, thick)
                c.drawPath(shape, thin)
            }
        }
    }

    private companion object {
        const val STEP = 20
        val BUTTONS = listOf(
            MotionEvent.BUTTON_PRIMARY, MotionEvent.BUTTON_SECONDARY, MotionEvent.BUTTON_TERTIARY,
            MotionEvent.BUTTON_BACK, MotionEvent.BUTTON_FORWARD,
        )
        val KEYS = mapOf(
            KeyEvent.KEYCODE_DEL to Keys.BACKSPACE, KeyEvent.KEYCODE_FORWARD_DEL to Keys.DELETE,
            KeyEvent.KEYCODE_ENTER to Keys.ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER to Keys.ENTER,
            KeyEvent.KEYCODE_TAB to Keys.TAB, KeyEvent.KEYCODE_ESCAPE to Keys.ESC,
            KeyEvent.KEYCODE_DPAD_LEFT to Keys.LEFT, KeyEvent.KEYCODE_DPAD_RIGHT to Keys.RIGHT,
            KeyEvent.KEYCODE_DPAD_UP to Keys.UP, KeyEvent.KEYCODE_DPAD_DOWN to Keys.DOWN,
            KeyEvent.KEYCODE_MOVE_HOME to Keys.HOME, KeyEvent.KEYCODE_MOVE_END to Keys.END,
            KeyEvent.KEYCODE_PAGE_UP to Keys.PAGE_UP, KeyEvent.KEYCODE_PAGE_DOWN to Keys.PAGE_DOWN,
        )

        /** Con gli stessi numeri di ui/viewer.slint. */
        val ICONS = listOf(
            PointerIcon.TYPE_ARROW, PointerIcon.TYPE_TEXT, PointerIcon.TYPE_HAND,
            PointerIcon.TYPE_HORIZONTAL_DOUBLE_ARROW, PointerIcon.TYPE_VERTICAL_DOUBLE_ARROW,
            PointerIcon.TYPE_TOP_LEFT_DIAGONAL_DOUBLE_ARROW, PointerIcon.TYPE_TOP_RIGHT_DIAGONAL_DOUBLE_ARROW,
            PointerIcon.TYPE_ALL_SCROLL, PointerIcon.TYPE_WAIT, PointerIcon.TYPE_CROSSHAIR, PointerIcon.TYPE_NO_DROP,
        )

        fun lines(vararg strokes: List<Float>) = Path().apply {
            for (s in strokes) {
                moveTo(s[0], s[1])
                for (i in 2 until s.size step 2) lineTo(s[i], s[i + 1])
            }
        }

        val ARROW = lines(listOf(0f, 0f, 0f, 17f, 4f, 13.5f, 6.8f, 19.5f, 9.6f, 18.2f, 6.9f, 12.4f, 12f, 12f)).apply { close() }
        private val WIDE = lines(listOf(-9f, 0f, 9f, 0f), listOf(-5f, -4f, -9f, 0f, -5f, 4f), listOf(5f, -4f, 9f, 0f, 5f, 4f))
        private val TALL = lines(listOf(0f, -9f, 0f, 9f), listOf(-4f, -5f, 0f, -9f, 4f, -5f), listOf(-4f, 5f, 0f, 9f, 4f, 5f))
        val SHAPES = mapOf(
            1 to lines(listOf(0f, -8f, 0f, 8f), listOf(-3f, -8f, 3f, -8f), listOf(-3f, 8f, 3f, 8f)),
            3 to WIDE, 4 to TALL, 5 to WIDE, 6 to WIDE,
            7 to Path(WIDE).apply { addPath(TALL) },
            8 to Path().apply { addCircle(0f, 0f, 7f, Path.Direction.CW); moveTo(0f, -4f); lineTo(0f, 0f); lineTo(3f, 2f) },
            9 to lines(listOf(-9f, 0f, 9f, 0f), listOf(0f, -9f, 0f, 9f)),
            10 to Path().apply { addCircle(0f, 0f, 8f, Path.Direction.CW); moveTo(-5.6f, -5.6f); lineTo(5.6f, 5.6f) },
        )
    }
}
