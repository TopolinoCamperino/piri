package io.github.topolinocamperino.piri

import android.content.Context
import android.content.SharedPreferences
import androidx.core.content.edit

object Settings {
    private fun prefs(context: Context): SharedPreferences = context.getSharedPreferences("piri", Context.MODE_PRIVATE)

    fun pcs(context: Context): List<Pc> =
        runCatching { Pcs.parse(prefs(context).getString("pcs", "[]")!!) }.getOrDefault(emptyList())
    fun savePcs(context: Context, list: List<Pc>) = prefs(context).edit { putString("pcs", Pcs.json(list)) }

    /** Vero: il dito muove il puntatore come su un touchpad. Falso: si tocca direttamente lo schermo del PC. */
    fun touchpad(context: Context) = prefs(context).getBoolean("touchpad", true)
    fun saveTouchpad(context: Context, on: Boolean) = prefs(context).edit { putBoolean("touchpad", on) }

    fun speed(context: Context) = prefs(context).getFloat("speed", 1f)
    fun saveSpeed(context: Context, speed: Float) = prefs(context).edit { putFloat("speed", speed) }

    /** Come i PC: si parte dalla lingua del telefono. */
    fun layout(context: Context): Layout {
        val italian = prefs(context).getString("layout", null)?.let { it == "it" }
            ?: (context.resources.configuration.locales[0].language == "it")
        return if (italian) Layout.ITALIAN else Layout.US
    }
    fun saveLayout(context: Context, italian: Boolean) = prefs(context).edit { putString("layout", if (italian) "it" else "us") }

    fun guided(context: Context) = prefs(context).getBoolean("guided", false)
    fun saveGuided(context: Context) = prefs(context).edit { putBoolean("guided", true) }
}
