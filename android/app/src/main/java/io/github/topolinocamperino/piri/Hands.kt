package io.github.topolinocamperino.piri

/**
 * Ctrl, Alt, Maiusc e Win dalla barra dei tasti. Un tocco vale per il prossimo tasto o clic, due
 * tocchi li tengono premuti (per esempio Alt, per scorrere le finestre con Tab), il terzo li lascia.
 */
class Hands(val typist: Typist, private val send: (Up) -> Unit) {
    enum class Hold { NO, ONCE, LOCKED }

    private val holds = LinkedHashMap<Scan, Hold>()
    private var pressed = emptyList<Scan>()
    var changed: () -> Unit = {}

    val idle get() = holds.isEmpty()
    fun hold(key: Scan) = holds[key] ?: Hold.NO

    fun toggle(key: Scan) {
        when (hold(key)) {
            Hold.NO -> holds[key] = Hold.ONCE
            Hold.ONCE -> {
                holds[key] = Hold.LOCKED
                key(key, true)
            }
            Hold.LOCKED -> {
                holds.remove(key)
                key(key, false)
            }
        }
        changed()
    }

    /** Rilascia tutto, per esempio quando si esce. */
    fun drop() {
        holds.filterValues { it == Hold.LOCKED }.keys.forEach { key(it, false) }
        holds.clear()
        changed()
    }

    fun press(k: Scan) {
        val once = take()
        typist.press(k, once)
    }

    fun type(text: String) {
        val command = holds.keys.any { it != Keys.SHIFT }
        val once = take()
        val c = text.firstOrNull() ?: return
        // Nelle scorciatoie la maiuscola messa dalla tastiera del telefono non conta.
        val stroke = if (once.isEmpty() && !command) null else typist.layout.stroke(if (command) c.lowercaseChar() else c)
        if (stroke == null) return typist.type(text)
        val held = once + listOfNotNull(Keys.SHIFT.takeIf { stroke.shift && it !in once }, Keys.ALT_GR.takeIf { stroke.altGr })
        typist.press(stroke.key, held)
        typist.type(text.drop(1))
    }

    /** Per il mouse: Ctrl+clic, Maiusc+trascina. */
    fun hold() {
        pressed = take()
        pressed.forEach { key(it, true) }
    }

    fun release() {
        pressed.reversed().forEach { key(it, false) }
        pressed = emptyList()
    }

    private fun take(): List<Scan> {
        val once = holds.filterValues { it == Hold.ONCE }.keys.toList()
        if (once.isNotEmpty()) {
            holds.keys.removeAll(once.toSet())
            changed()
        }
        return once
    }

    private fun key(k: Scan, down: Boolean) = send(Up.Key(k.code, k.ext, down))
}
