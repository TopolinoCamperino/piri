package io.github.topolinocamperino.piri

import android.app.Application
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat

class App : Application() {
    override fun onCreate() {
        super.onCreate()
        Clips.start(this)
        Sessions.listeners += { SessionService.follow(this) }
    }
}

/** Tiene in vita sessioni e trasferimenti mentre si usa un'altra app. */
class SessionService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == STOP) {
            stop()
            return START_NOT_STICKY
        }
        if (active().isEmpty()) stopSelf()
        return START_NOT_STICKY
    }

    override fun onCreate() {
        super.onCreate()
        running = this
        // Subito: Android chiude l'app se il servizio finisce prima di mostrare la notifica.
        notice()
    }

    override fun onDestroy() {
        running = null
        super.onDestroy()
    }

    /** L'app è stata tolta da quelle recenti: vale come disconnettersi. */
    override fun onTaskRemoved(rootIntent: Intent?) = stop()

    private fun stop() {
        MainActivity.current?.leaveAll()
        Sessions.all.values.toList().forEach(Sessions::close)
        stopSelf()
    }

    private fun notice() {
        getSystemService(NotificationManager::class.java)
            .createNotificationChannel(NotificationChannel("sessione", getString(R.string.sessions), NotificationManager.IMPORTANCE_LOW))
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val stop = PendingIntent.getService(this, 1, Intent(this, SessionService::class.java).setAction(STOP), PendingIntent.FLAG_IMMUTABLE)
        val n = NotificationCompat.Builder(this, "sessione")
            .setSmallIcon(R.drawable.ic_piri)
            .setContentTitle(getString(R.string.connected_to, active().joinToString { it.pc.name }))
            .setContentIntent(open)
            .addAction(0, getString(R.string.disconnect), stop)
            .setOngoing(true)
            .build()
        ServiceCompat.startForeground(this, 1, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
    }

    companion object {
        private const val STOP = "stop"
        private var running: SessionService? = null

        private fun active() = Sessions.all.values.filter { it.state != Session.State.ENDED }

        fun follow(context: Context) {
            val service = running
            when {
                active().isEmpty() -> service?.stopSelf()
                service != null -> service.notice()
                // Android lo permette solo a un'app visibile; altrimenti si fa senza.
                else -> runCatching { context.startForegroundService(Intent(context, SessionService::class.java)) }
            }
        }
    }
}
