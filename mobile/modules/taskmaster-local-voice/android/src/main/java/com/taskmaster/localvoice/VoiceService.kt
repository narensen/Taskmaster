package com.taskmaster.localvoice

import android.app.*
import android.content.Intent
import android.os.PowerManager

/** Only an explicit, user-initiated call owns the microphone and CPU lock. */
class VoiceService : Service() {
  companion object {
    @Volatile var current: DuplexCall? = null
    @Volatile var assistant: LiveVoice? = null
    const val END = "dev.taskmaster.END_VOICE"
  }
  private var lock: PowerManager.WakeLock? = null
  override fun onBind(intent: Intent?) = null
  override fun onStartCommand(intent: Intent?, flags: Int, id: Int): Int {
    val call = current
    val live = assistant
    if (intent?.action == END || (call == null && live == null)) {
      live?.finish()
      call?.close("Call ended")
      stopSelf()
      return START_NOT_STICKY
    }
    try {
      val channel = "taskmaster_voice"
      val manager = getSystemService(NotificationManager::class.java)
      if (android.os.Build.VERSION.SDK_INT >= 26)
        manager.createNotificationChannel(NotificationChannel(channel, "Voice calls", NotificationManager.IMPORTANCE_LOW))
      val end = PendingIntent.getService(this, 1, Intent(this, VoiceService::class.java).setAction(END), PendingIntent.FLAG_IMMUTABLE)
      val builder = if (android.os.Build.VERSION.SDK_INT >= 26) Notification.Builder(this, channel) else Notification.Builder(this)
      builder.setContentTitle(if (live != null) "Taskmaster Voice" else "PersonaPlex").setContentText("Voice mode active")
        .setSmallIcon(android.R.drawable.ic_btn_speak_now).setOngoing(true)
        .addAction(android.R.drawable.ic_menu_close_clear_cancel, "End voice", end)
      packageManager.getLaunchIntentForPackage(packageName)?.let {
        builder.setContentIntent(PendingIntent.getActivity(this, 0, it, PendingIntent.FLAG_IMMUTABLE))
      }
      startForeground(7432, builder.build())
      if (lock == null) lock = getSystemService(PowerManager::class.java)
        .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Taskmaster:Voice").apply { acquire(3600000L) }
    } catch (_: Exception) {
      live?.finish()
      call?.close("Keep Taskmaster open while starting a call and allow microphone access.")
      stopSelf()
    }
    return START_NOT_STICKY
  }
  override fun onTaskRemoved(rootIntent: Intent?) { assistant?.finish(); current?.close("Call ended"); stopSelf() }
  override fun onDestroy() {
    lock?.let { if (it.isHeld) it.release() }
    super.onDestroy()
  }
}
