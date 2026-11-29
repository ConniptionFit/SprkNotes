package dev.sprknotes.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder

// The ongoing "SprkNotes is transcribing" notification. Android only lets an app keep using the
// microphone with the screen off or in the background while a foreground service of type
// "microphone" is showing, and the notification is the honest signal that the microphone is in use.
// The service holds no audio and does no work: the Rust side captures and transcribes.
class TranscribeService : Service() {
  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    val nm = getSystemService(NotificationManager::class.java)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
      nm.createNotificationChannel(
        NotificationChannel(CHANNEL, "Transcribing", NotificationManager.IMPORTANCE_LOW).apply {
          description = "Shown while SprkNotes is transcribing"
          setShowBadge(false)
        },
      )
    }
    val open = PendingIntent.getActivity(
      this, 0, Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
      PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )
    val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) Notification.Builder(this, CHANNEL) else Notification.Builder(this)
    val note = builder
      .setSmallIcon(R.drawable.ic_stat_sprk)
      .setContentTitle("SprkNotes is transcribing")
      .setContentText("Tap to open")
      .setContentIntent(open)
      .setOngoing(true)
      .setOnlyAlertOnce(true)
      .build()
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
      startForeground(ID, note, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE)
    } else {
      startForeground(ID, note)
    }
    return START_NOT_STICKY
  }

  private companion object {
    const val CHANNEL = "transcribing"
    const val ID = 1
  }
}
