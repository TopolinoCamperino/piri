package io.github.topolinocamperino.piri

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.text.TextUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView

// Pochi mattoni per comporre le schermate, con gli stessi colori di ui/theme.slint.

const val FILL = ViewGroup.LayoutParams.MATCH_PARENT
const val WRAP = ViewGroup.LayoutParams.WRAP_CONTENT

fun Context.dp(v: Number): Int = (v.toFloat() * resources.displayMetrics.density + 0.5f).toInt()

fun Context.label(text: CharSequence, size: Float, color: Int, bold: Boolean = false) = TextView(this).apply {
    this.text = text
    setTextSize(TypedValue.COMPLEX_UNIT_SP, size)
    setTextColor(getColor(color))
    if (bold) typeface = android.graphics.Typeface.create("sans-serif-medium", android.graphics.Typeface.NORMAL)
}

fun Context.box(color: Int, radius: Number, touch: Boolean = false): android.graphics.drawable.Drawable {
    val shape = GradientDrawable().apply {
        setColor(getColor(color))
        cornerRadius = dp(radius).toFloat()
    }
    return if (touch) RippleDrawable(ColorStateList.valueOf(getColor(R.color.ripple)), shape, null) else shape
}

fun Context.action(text: CharSequence, strong: Boolean, dark: Boolean = false, click: () -> Unit) =
    label(text, 14f, if (strong || dark) R.color.white else R.color.ink, bold = true).apply {
        gravity = Gravity.CENTER
        minHeight = dp(44)
        setPadding(dp(18), 0, dp(18), 0)
        background = box(if (strong) R.color.accent else if (dark) R.color.night_key else R.color.soft, 12, touch = true)
        maxLines = 1
        ellipsize = TextUtils.TruncateAt.END
        accessibilityDelegate = AsButton
        setOnClickListener { click() }
    }

fun Context.icon(res: Int, color: Int) = ImageView(this).apply {
    setImageResource(res)
    imageTintList = ColorStateList.valueOf(getColor(color))
}

fun Context.column(vararg views: View) = LinearLayout(this).apply {
    orientation = LinearLayout.VERTICAL
    views.forEach(::addView)
}

fun Context.row(vararg views: View) = LinearLayout(this).apply {
    gravity = Gravity.CENTER_VERTICAL
    views.forEach(::addView)
}

fun <T : View> T.sized(w: Int, h: Int, weight: Float = 0f, left: Int = 0, top: Int = 0): T = apply {
    layoutParams = LinearLayout.LayoutParams(w, h, weight).apply {
        leftMargin = left
        topMargin = top
    }
}

/** Per i lettori di schermo: è un pulsante. */
object AsButton : View.AccessibilityDelegate() {
    override fun onInitializeAccessibilityNodeInfo(host: View, info: android.view.accessibility.AccessibilityNodeInfo) {
        super.onInitializeAccessibilityNodeInfo(host, info)
        info.className = "android.widget.Button"
    }
}
