package io.github.topolinocamperino.piri

import kotlin.math.max
import kotlin.math.min

/** Che parte dello schermo del PC si vede e dove. Le misure sono in punti del telefono. */
class Viewport {
    private var width = 0f
    private var height = 0f
    private var pictureWidth = 0f
    private var pictureHeight = 0f
    var zoom = 1f
        private set
    /** Angolo in alto a sinistra dell'immagine. */
    var left = 0f
        private set
    var top = 0f
        private set

    val ready get() = width > 0 && height > 0 && pictureWidth > 0 && pictureHeight > 0
    /** Punti del telefono per ogni punto del PC. */
    val scale get() = if (ready) min(width / pictureWidth, height / pictureHeight) * zoom else 1f
    val shownWidth get() = pictureWidth * scale
    val shownHeight get() = pictureHeight * scale

    fun resize(w: Float, h: Float) {
        width = w
        height = h
        clamp()
    }

    fun picture(w: Int, h: Int) {
        if (w.toFloat() == pictureWidth && h.toFloat() == pictureHeight) return
        pictureWidth = w.toFloat()
        pictureHeight = h.toFloat()
        zoom = 1f
        clamp()
    }

    /** Ingrandisce tenendo fermo il punto sotto le dita. */
    fun zoomBy(factor: Float, x: Float, y: Float) {
        if (!ready) return
        val before = scale
        zoom = (zoom * factor).coerceIn(1f, MAX_ZOOM)
        val real = scale / before
        left = x - (x - left) * real
        top = y - (y - top) * real
        clamp()
    }

    fun pan(dx: Float, dy: Float) {
        left += dx
        top += dy
        clamp()
    }

    /** Da intero a riempire lo schermo del telefono, e viceversa. */
    fun toggleFill(x: Float, y: Float) {
        if (!ready) return
        val fill = max(width / pictureWidth, height / pictureHeight) / min(width / pictureWidth, height / pictureHeight)
        zoomBy(if (zoom > 1.01f) 1f / zoom else fill.coerceAtLeast(1.5f), x, y)
    }

    /** Sposta la vista quanto basta perché il puntatore (da 0 a 1) non esca. */
    fun follow(x: Float, y: Float) {
        if (!ready) return
        val (mx, my) = width * MARGIN to height * MARGIN
        val (px, py) = left + x * shownWidth to top + y * shownHeight
        pan(px.coerceIn(mx, width - mx) - px, py.coerceIn(my, height - my) - py)
    }

    fun toPicture(x: Float, y: Float): Pair<Float, Float> =
        ((x - left) / shownWidth).coerceIn(0f, 1f) to ((y - top) / shownHeight).coerceIn(0f, 1f)

    private fun clamp() {
        if (!ready) return
        left = axis(left, shownWidth, width)
        top = axis(top, shownHeight, height)
    }

    private fun axis(start: Float, size: Float, room: Float) =
        if (size <= room) (room - size) / 2 else start.coerceIn(room - size, 0f)

    private companion object {
        const val MAX_ZOOM = 10f
        const val MARGIN = 0.18f
    }
}
