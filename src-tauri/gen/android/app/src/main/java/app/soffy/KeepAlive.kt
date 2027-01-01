package app.soffy

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat

// Android cuts the network of an app that is not in front. A terminal or a
// tunnel has to outlive a look at another app, so while one is open this
// service holds the app in the foreground state, which the system grants only
// together with a notification that says so.
class KeepAlive : Service() {
  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    try {
      // Owed to the system once it was asked to start the service, even when
      // the last connection has closed in the meantime.
      ServiceCompat.startForeground(
        this,
        NOTICE,
        notice(this, open),
        if (Build.VERSION.SDK_INT >= 34) ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE else 0
      )
      running = this
      state = UP
      if (open == 0) stopSelf()
    } catch (refused: RuntimeException) {
      // The system's to refuse. The connections are then as safe as without
      // this service, and the app is not to end over it.
      stopSelf()
    }
    return START_NOT_STICKY
  }

  override fun onDestroy() {
    // Not when a newer start is already on its way.
    if (running === this) {
      running = null
      state = DOWN
    }
    super.onDestroy()
  }

  // Swiped out of the recent apps: the connections end with the app.
  override fun onTaskRemoved(rootIntent: Intent?) {
    stopSelf()
  }

  // Everything here runs on the main thread.
  companion object {
    private const val CHANNEL = "connections"
    private const val NOTICE = 1

    private const val DOWN = 0
    private const val STARTING = 1
    private const val UP = 2

    private var state = DOWN
    private var running: KeepAlive? = null
    private var open = 0

    /** How many connections are open now: starts the service, updates its notification or ends it. */
    fun keep(context: Context, count: Int) {
      open = count
      val service = Intent(context, KeepAlive::class.java)
      when {
        // One that is still starting sees the zero itself, and stops.
        count == 0 -> if (state == UP) {
          state = DOWN
          context.stopService(service)
        }
        state == UP ->
          context.getSystemService(NotificationManager::class.java).notify(NOTICE, notice(context, count))
        state == DOWN -> try {
          ContextCompat.startForegroundService(context, service)
          state = STARTING
        } catch (refused: IllegalStateException) {
          // Not allowed while the app is in the background: see `again`.
        }
      }
    }

    /** The app is in front again: start what the system refused to start from the background. */
    fun again(context: Context) {
      if (open > 0 && state == DOWN) keep(context, open)
    }

    private fun notice(context: Context, count: Int): Notification {
      if (Build.VERSION.SDK_INT >= 26) {
        // Low: it is there to be found, not to interrupt.
        context.getSystemService(NotificationManager::class.java).createNotificationChannel(
          NotificationChannel(
            CHANNEL,
            context.getString(R.string.connections_channel),
            NotificationManager.IMPORTANCE_LOW
          )
        )
      }
      val show = PendingIntent.getActivity(
        context,
        0,
        Intent(context, MainActivity::class.java),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
      )
      return NotificationCompat.Builder(context, CHANNEL)
        .setSmallIcon(R.drawable.ic_notification)
        .setContentTitle(context.getString(R.string.connections_title))
        .setContentText(context.resources.getQuantityString(R.plurals.connections_open, count, count))
        .setContentIntent(show)
        .setOngoing(true)
        .setOnlyAlertOnce(true)
        .setShowWhen(false)
        .setCategory(NotificationCompat.CATEGORY_SERVICE)
        // At once: by default the system holds such a notification back for ten seconds.
        .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
        .build()
    }
  }
}
