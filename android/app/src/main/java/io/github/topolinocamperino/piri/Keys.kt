package io.github.topolinocamperino.piri

import java.nio.CharBuffer
import java.nio.charset.Charset

/** Un tasto fisico della tastiera del PC. */
data class Scan(val code: Int, val ext: Boolean = false)

object Keys {
    val ESC = Scan(0x01)
    val BACKSPACE = Scan(0x0e)
    val TAB = Scan(0x0f)
    val ENTER = Scan(0x1c)
    val SPACE = Scan(0x39)
    val CTRL = Scan(0x1d)
    val SHIFT = Scan(0x2a)
    val ALT = Scan(0x38)
    val ALT_GR = Scan(0x38, true)
    val WIN = Scan(0x5b, true)
    val HOME = Scan(0x47, true)
    val UP = Scan(0x48, true)
    val PAGE_UP = Scan(0x49, true)
    val LEFT = Scan(0x4b, true)
    val RIGHT = Scan(0x4d, true)
    val END = Scan(0x4f, true)
    val DOWN = Scan(0x50, true)
    val PAGE_DOWN = Scan(0x51, true)
    val INSERT = Scan(0x52, true)
    val DELETE = Scan(0x53, true)
    val PRINT = Scan(0x37, true)

    /** Da F1 a F12. */
    fun function(n: Int) = Scan(if (n <= 10) 0x3a + n else 0x4c + n)

    /** Da un tasto di una tastiera collegata al telefono, con i numeri di Linux. */
    fun fromLinux(code: Int): Scan? = when (code) {
        in 1..83, 86, 87, 88 -> Scan(code)
        else -> extended[code]?.let { Scan(it, true) }
    }

    private val extended = mapOf(
        96 to 0x1c, 97 to 0x1d, 98 to 0x35, 99 to 0x37, 100 to 0x38, 102 to 0x47, 103 to 0x48, 104 to 0x49,
        105 to 0x4b, 106 to 0x4d, 107 to 0x4f, 108 to 0x50, 109 to 0x51, 110 to 0x52, 111 to 0x53,
        113 to 0x20, 114 to 0x2e, 115 to 0x30, 125 to 0x5b, 126 to 0x5c, 127 to 0x5d,
        163 to 0x19, 164 to 0x22, 165 to 0x10, 166 to 0x24,
    )
}

/** Un tasto con ciò che va tenuto premuto per ottenere un carattere. */
data class Stroke(val key: Scan, val shift: Boolean = false, val altGr: Boolean = false)

/** Disposizione di tastiera: il PC ne riceve il numero e legge i tasti di conseguenza. */
class Layout private constructor(val id: Int, rows: List<Row>) {
    private class Row(val first: Int, val plain: String, val shift: String)

    private val strokes = HashMap<Char, Stroke>().apply {
        for (r in rows) {
            r.shift.forEachIndexed { i, c -> put(c, Stroke(Scan(r.first + i), shift = true)) }
            r.plain.forEachIndexed { i, c -> put(c, Stroke(Scan(r.first + i))) }
        }
        put(' ', Stroke(Keys.SPACE))
        put('\n', Stroke(Keys.ENTER))
        put('\t', Stroke(Keys.TAB))
    }

    fun stroke(c: Char): Stroke? = strokes[c]

    companion object {
        val US = Layout(
            0x0409,
            listOf(
                Row(0x02, "1234567890-=", "!@#$%^&*()_+"),
                Row(0x10, "qwertyuiop[]", "QWERTYUIOP{}"),
                Row(0x1e, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
                Row(0x2b, "\\zxcvbnm,./", "|ZXCVBNM<>?"),
            ),
        )
        val ITALIAN = Layout(
            0x0410,
            listOf(
                Row(0x02, "1234567890'ì", "!\"£$%&/()=?^"),
                Row(0x10, "qwertyuiopè+", "QWERTYUIOPé*"),
                Row(0x1e, "asdfghjklòà\\", "ASDFGHJKLç°|"),
                Row(0x2b, "ùzxcvbnm,.-", "§ZXCVBNM;:_"),
                Row(0x56, "<", ">"),
            ),
        ).apply {
            for ((c, scan) in listOf('€' to 0x12, '[' to 0x1a, ']' to 0x1b, '@' to 0x27, '#' to 0x28)) {
                strokes[c] = Stroke(Scan(scan), altGr = true)
            }
            for ((c, scan) in listOf('{' to 0x1a, '}' to 0x1b)) {
                strokes[c] = Stroke(Scan(scan), shift = true, altGr = true)
            }
        }
    }
}

/** Trasforma il testo della tastiera del telefono nei tasti del PC. */
class Typist(var layout: Layout, private val send: (Up) -> Unit) {
    private fun key(k: Scan, down: Boolean) = send(Up.Key(k.code, k.ext, down))

    fun press(k: Scan, held: Collection<Scan> = emptyList()) {
        held.forEach { key(it, true) }
        key(k, true)
        key(k, false)
        held.reversed().forEach { key(it, false) }
    }

    fun type(text: String) {
        val clean = text.replace("\r\n", "\n").replace('\r', '\n').replace('\u00a0', ' ')
        val loose = StringBuilder()
        for (c in clean) {
            val stroke = layout.stroke(c)
            val code = if (stroke == null) numpadCode(c) else null
            if (stroke == null && code == null) {
                loose.append(c)
                continue
            }
            paste(loose)
            if (stroke != null) {
                press(stroke.key, listOfNotNull(Keys.SHIFT.takeIf { stroke.shift }, Keys.ALT_GR.takeIf { stroke.altGr }))
            } else {
                key(Keys.ALT, true)
                code!!.forEach { press(Scan(NUMPAD[it - '0'])) }
                key(Keys.ALT, false)
            }
        }
        paste(loose)
    }

    /** Emoji e alfabeti che nessun tasto produce passano dagli appunti del PC. */
    private fun paste(text: StringBuilder) {
        if (text.isEmpty()) return
        send(Up.Clipboard(text.toString()))
        press(Scan(0x2f), listOf(Keys.CTRL))
        text.clear()
    }

    private companion object {
        val NUMPAD = intArrayOf(0x52, 0x4f, 0x50, 0x51, 0x4b, 0x4c, 0x4d, 0x47, 0x48, 0x49)
        val WINDOWS: Charset = Charset.forName("windows-1252")

        /** Alt+0201 scrive É in qualunque programma, anche se la tastiera non ha quel tasto. */
        fun numpadCode(c: Char): String? {
            if (c < ' ') return null
            val encoder = WINDOWS.newEncoder()
            if (!encoder.canEncode(c)) return null
            return "%04d".format(encoder.encode(CharBuffer.wrap(charArrayOf(c))).get().toInt() and 0xff)
        }
    }
}

/**
 * Tiene il conto di ciò che la tastiera del telefono ha scritto, anche mentre corregge o
 * completa le parole, e invia solo la differenza.
 */
class Echo(private val erase: (Int) -> Unit, private val type: (String) -> Unit) {
    var sent = ""
        private set

    fun update(now: String) {
        if (now == sent) return
        var same = now.commonPrefixWith(sent).length
        // Mai a metà di un'emoji: sul PC si cancella intera.
        if (same > 0 && now[same - 1].isHighSurrogate()) same--
        val old = sent.substring(same)
        sent = now
        if (old.isNotEmpty()) erase(old.codePointCount(0, old.length))
        if (now.length > same) type(now.substring(same))
    }

    fun forget() {
        sent = ""
    }
}
