package com.taskmaster.localvoice

import android.app.*
import android.content.Intent
import android.os.PowerManager

/** Only an explicit, user-initiated call owns the microphone and CPU lock. */
class VoiceService : Service() {
  companion object {
    @Volatile var current: DuplexCall? = null
    @Volatile var assistant: LiveVoice? = null
    /** Somebody already talks through this phone's microphone. */
    val busy get() = current != null || assistant != null || desk != null
    @Volatile internal var desk: DeskVoice? = null
    const val END = "dev.taskmaster.END_VOICE"
  }
  private var lock: PowerManager.WakeLock? = null
  override fun onBind(intent: Intent?) = null
  override fun onStartCommand(intent: Intent?, flags: Int, id: Int): Int {
    val call = current
    val live = assistant
    val phone = Calls.now?.takeIf { it.view.value.stage != Stage.RINGING }
    val through = desk
    if (intent?.action == END || (call == null && live == null && phone == null && through == null)) {
      if (phone != null) Calls.hangUp(this)
      live?.finish()
      through?.finish()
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
      builder.setContentTitle(if (live != null || through != null) "Taskmaster Voice" else "PersonaPlex").setContentText("Voice mode active")
        .setSmallIcon(android.R.drawable.ic_btn_speak_now).setOngoing(true)
        .addAction(android.R.drawable.ic_menu_close_clear_cancel, "End voice", end)
      packageManager.getLaunchIntentForPackage(packageName)?.let {
        builder.setContentIntent(PendingIntent.getActivity(this, 0, it, PendingIntent.FLAG_IMMUTABLE))
      }
      startForeground(7432, if (phone != null) Calls.ongoing(this, phone) else builder.build())
      if (lock == null) lock = getSystemService(PowerManager::class.java)
        .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Taskmaster:Voice").apply { acquire(3600000L) }
    } catch (_: Exception) {
      if (phone != null) Calls.hangUp(this)
      live?.finish()
      through?.finish()
      call?.close("Keep Taskmaster open while starting a call and allow microphone access.")
      stopSelf()
    }
    return START_NOT_STICKY
  }
  /** Swiped away. A call or talk with a bot goes on, as any call does, until someone hangs up. */
  override fun onTaskRemoved(rootIntent: Intent?) {
    assistant?.finish()
    desk?.finish()
    current?.close("Call ended")
    if (Calls.now?.pickedUp != true) stopSelf()
  }
  override fun onDestroy() {
    lock?.let { if (it.isHeld) it.release() }
    super.onDestroy()
  }
}
