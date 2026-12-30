package io.github.topolinocamperino.piri

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.Signature
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import kotlin.concurrent.thread

class Update(val version: String, val address: String)

/** Le stesse release pubbliche dei PC; qui l'aggiornamento è `PIRI.apk`. */
object Updates {
    private const val LATEST = "https://api.github.com/repos/TopolinoCamperino/piri/releases/latest"
    private const val PROGRAM = "PIRI.apk"

    var found: Update? = null
        private set
    /** Da 0 a 1 mentre scarica. */
    var progress: Float? = null
        private set
    var failed = false
        private set
    private val main by lazy { Handler(Looper.getMainLooper()) }
    private var checked = 0L

    /** Al massimo una volta al giorno, o ogni ora se non ci si riesce. */
    fun look(changed: () -> Unit) {
        val now = SystemClock.elapsedRealtime()
        if (now < checked) return
        checked = now + 3600_000
        thread {
            runCatching(::check).onSuccess {
                main.post {
                    checked = now + 24 * 3600_000
                    found = it
                    changed()
                }
            }
        }
    }

    fun start(activity: Activity, changed: () -> Unit) {
        val update = found ?: return
        if (progress != null) return
        progress = 0f
        failed = false
        changed()
        thread {
            val file = runCatching {
                download(activity.applicationContext, update) { p -> main.post { if (p - (progress ?: 1f) > 0.02f) { progress = p; changed() } } }
            }.onFailure { Log.w("PIRI", "aggiornamento non riuscito", it) }
            main.post {
                progress = null
                failed = file.mapCatching { install(activity, it) }.isFailure
                changed()
            }
        }
    }

    fun newer(version: String, than: String): Boolean {
        fun numbers(v: String) = v.split('.').map { it.toIntOrNull() ?: return null }.takeIf { it.size == 3 }
        val (a, b) = (numbers(version) ?: return false) to (numbers(than) ?: return false)
        return a.zip(b).firstOrNull { (x, y) -> x != y }?.let { (x, y) -> x > y } == true
    }

    fun choose(json: String, current: String): Update? {
        val release = JSONObject(json)
        val version = release.getString("tag_name").removePrefix("v")
        if (!newer(version, current)) return null
        val assets = release.getJSONArray("assets")
        return (0 until assets.length()).map(assets::getJSONObject).firstOrNull { it.getString("name") == PROGRAM }
            ?.let { Update(version, it.getString("browser_download_url")) }
    }

    fun check(): Update? = choose(open(LATEST).inputStream.use { it.readBytes().decodeToString() }, BuildConfig.VERSION_NAME)

    /** Scarica l'app e controlla che sia firmata con la stessa chiave di questa. */
    fun download(context: Context, update: Update, progress: (Float) -> Unit): File {
        val folder = File(context.cacheDir, "aggiornamento").apply { deleteRecursively(); mkdirs() }
        val file = File(folder, PROGRAM)
        val from = open(update.address)
        val total = from.contentLengthLong
        from.inputStream.use { input ->
            file.outputStream().use { out ->
                val buf = ByteArray(64 shl 10)
                var done = 0L
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    out.write(buf, 0, n)
                    done += n
                    if (done > 100 shl 20) throw IOException("aggiornamento troppo grande")
                    if (total > 0) progress(done.toFloat() / total)
                }
            }
        }
        val flags = PackageManager.GET_SIGNING_CERTIFICATES
        val pm = context.packageManager
        val got = pm.getPackageArchiveInfo(file.path, flags)
        val mine = pm.getPackageInfo(context.packageName, flags)
        fun keys(s: Array<Signature>?) = s.orEmpty().toSet()
        val genuine = got?.packageName == context.packageName &&
            keys(got.signingInfo?.apkContentsSigners).let { it.isNotEmpty() && it == keys(mine.signingInfo?.apkContentsSigners) }
        if (!genuine) {
            file.delete()
            throw IOException("firma dell'aggiornamento non valida")
        }
        return file
    }

    /** Da qui in poi chiede conferma Android. */
    fun install(context: Context, file: File) = context.startActivity(
        Intent(Intent.ACTION_VIEW)
            .setDataAndType(Clips.uri(context, file), "application/vnd.android.package-archive")
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION),
    )

    private fun open(address: String) = (URL(address).openConnection() as HttpURLConnection).apply {
        connectTimeout = 10_000
        readTimeout = 30_000
        setRequestProperty("User-Agent", "PIRI")
    }
}
