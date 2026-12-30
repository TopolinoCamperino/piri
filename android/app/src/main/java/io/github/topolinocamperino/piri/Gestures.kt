package io.github.topolinocamperino.piri

import android.os.Handler
import android.os.Looper
import android.view.MotionEvent
import android.view.VelocityTracker
import kotlin.math.abs
import kotlin.math.hypot

/** Riconosce i gesti; che cosa facciano lo decide [Target]. Le distanze sono in punti dello schermo. */
class Gestures(private val density: Float, private val target: Target) {
    interface Target {
        /** Un dito si è appoggiato: ferma ciò che era in movimento. */
        fun touched()
        /** Un dito che scorre. (x, y) è dove si trova, (dx, dy) di quanto si è mosso in `ms` millisecondi. */
        fun moved(x: Float, y: Float, dx: Float, dy: Float, ms: Long)
        fun moveEnded(vx: Float, vy: Float)
        /** Tocco breve: con un dito 0, con due 1, con tre 2, come i pulsanti del mouse. */
        fun tapped(button: Int, x: Float, y: Float)
        /** Il dito è rimasto fermo: se ora si muove trascina, se si alza è un clic destro. */
        fun held()
        fun dragStarted(x: Float, y: Float)
        fun dragged(x: Float, y: Float, dx: Float, dy: Float, ms: Long)
        fun dragEnded()
        fun scrolled(x: Float, y: Float, dx: Float, dy: Float)
        fun scrollEnded(vx: Float, vy: Float)
        fun pinched(factor: Float, x: Float, y: Float, dx: Float, dy: Float)
        /** Tre dita verso l'alto (vero) o verso il basso. */
        fun swiped(up: Boolean)
    }

    private enum class State { IDLE, ONE, MOVE, HELD, DRAG, MANY, SCROLL, PINCH, DONE }

    private val timer = Handler(Looper.getMainLooper())
    private val slop = 6 * density
    private var state = State.IDLE
    private var fingers = 0
    private var startX = 0f
    private var startY = 0f
    private var startTime = 0L
    private var lastX = 0f
    private var lastY = 0f
    private var lastTime = 0L
    private var span = 0f
    private var tracker: VelocityTracker? = null

    private val hold = Runnable {
        if (state == State.ONE) {
            state = State.HELD
            target.held()
        }
    }

    fun touch(e: MotionEvent) {
        tracker?.addMovement(e)
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                target.touched()
                tracker = VelocityTracker.obtain().apply { addMovement(e) }
                state = State.ONE
                fingers = 1
                startTime = e.eventTime
                start(e.x, e.y, e.eventTime)
                timer.postDelayed(hold, HOLD)
            }
            MotionEvent.ACTION_POINTER_DOWN -> {
                timer.removeCallbacks(hold)
                if (state == State.DRAG || state == State.HELD || state == State.DONE) return
                fingers = maxOf(fingers, e.pointerCount)
                // Il centro delle dita cambia di colpo: si riparte da qui.
                if (state != State.PINCH) state = State.MANY
                measure(e) { x, y, s -> start(x, y, e.eventTime); span = s }
            }
            MotionEvent.ACTION_MOVE -> move(e)
            MotionEvent.ACTION_POINTER_UP -> when (state) {
                State.SCROLL -> {
                    fling(target::scrollEnded)
                    state = State.DONE
                }
                State.PINCH -> state = State.DONE
                State.DRAG -> {
                    // Se si alza il primo dito, trascina quello che resta.
                    val left = if (e.actionIndex == 0) 1 else 0
                    lastX = e.getX(left)
                    lastY = e.getY(left)
                }
                else -> {}
            }
            MotionEvent.ACTION_UP -> {
                timer.removeCallbacks(hold)
                when (state) {
                    State.ONE -> target.tapped(0, startX, startY)
                    State.HELD -> target.tapped(1, startX, startY)
                    State.MANY -> if (e.eventTime - startTime < TAP) target.tapped(minOf(fingers, 3) - 1, startX, startY)
                    State.MOVE -> fling(target::moveEnded)
                    State.DRAG -> target.dragEnded()
                    else -> {}
                }
                finish()
            }
            MotionEvent.ACTION_CANCEL -> {
                timer.removeCallbacks(hold)
                if (state == State.DRAG) target.dragEnded()
                finish()
            }
        }
    }

    private fun move(e: MotionEvent) {
        if (state == State.MANY || state == State.SCROLL || state == State.PINCH) {
            if (e.pointerCount >= 2) measure(e) { x, y, s -> many(x, y, s, e.eventTime) }
            return
        }
        val (x, y) = e.x to e.y
        val far = hypot(x - startX, y - startY) > slop
        when (state) {
            State.ONE -> if (far) {
                timer.removeCallbacks(hold)
                state = State.MOVE
                start(x, y, e.eventTime)
            }
            State.HELD -> if (far) {
                state = State.DRAG
                target.dragStarted(startX, startY)
                step(x, y, e.eventTime, target::dragged)
            }
            State.MOVE -> step(x, y, e.eventTime, target::moved)
            State.DRAG -> step(x, y, e.eventTime, target::dragged)
            else -> {}
        }
    }

    private fun many(x: Float, y: Float, s: Float, time: Long) {
        if (state == State.MANY) {
            val moved = hypot(x - startX, y - startY)
            if (fingers >= 3) {
                if (abs(y - startY) > 48 * density) {
                    state = State.DONE
                    target.swiped(y < startY)
                }
                return
            }
            val opened = abs(s - span)
            state = when {
                opened > 2 * slop && opened > moved -> State.PINCH
                moved > slop * 1.5f && moved > opened -> State.SCROLL
                else -> return
            }
            span = s
            lastX = x
            lastY = y
        }
        when (state) {
            State.SCROLL -> target.scrolled(startX, startY, x - lastX, y - lastY)
            State.PINCH -> if (span > 0) target.pinched(s / span, x, y, x - lastX, y - lastY)
            else -> {}
        }
        span = s
        lastX = x
        lastY = y
        lastTime = time
    }

    private fun step(x: Float, y: Float, time: Long, to: (Float, Float, Float, Float, Long) -> Unit) {
        to(x, y, x - lastX, y - lastY, (time - lastTime).coerceAtLeast(1))
        lastX = x
        lastY = y
        lastTime = time
    }

    private fun start(x: Float, y: Float, time: Long) {
        startX = x
        startY = y
        lastX = x
        lastY = y
        lastTime = time
    }

    /** Centro delle dita e loro distanza media dal centro. */
    private fun measure(e: MotionEvent, use: (Float, Float, Float) -> Unit) {
        val all = 0 until e.pointerCount
        val x = all.map(e::getX).average().toFloat()
        val y = all.map(e::getY).average().toFloat()
        use(x, y, all.map { hypot(e.getX(it) - x, e.getY(it) - y) }.average().toFloat())
    }

    private fun fling(to: (Float, Float) -> Unit) {
        val t = tracker ?: return
        t.computeCurrentVelocity(1000)
        to(t.xVelocity, t.yVelocity)
    }

    private fun finish() {
        state = State.IDLE
        tracker?.recycle()
        tracker = null
    }

    private companion object {
        const val HOLD = 380L
        const val TAP = 350L
    }
}
