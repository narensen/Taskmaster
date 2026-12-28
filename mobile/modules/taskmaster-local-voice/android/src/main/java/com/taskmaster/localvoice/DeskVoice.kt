package com.taskmaster.localvoice

import android.content.Context
import android.content.Intent
import android.media.AudioAttributes
import android.util.Base64
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

/** Talk where the paired computer hears and speaks. The app carries the sound there and back. */
internal class DeskVoice(private val context: Context, private val emit: (String, String) -> Unit) {
  private companion object {
    const val HOUR_MS = 3600_000L
    const val ALWAYS = Long.MAX_VALUE
  }

  private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
  private val mouth = Mouth(AudioAttributes.USAGE_ASSISTANT)
  private val spare = SpareVoice(context, AudioAttributes.USAGE_ASSISTANT)
  private var saying: Job? = null
  @Volatile private var open = true
  private val ears: Ears = Ears({ mouth.loudness }, object : Ears.Told {
    override fun level(level: Float) {}
    override fun began() = emit("hearing", "")
    override fun heard(wav: ByteArray) {
      emit("audio", Base64.encodeToString(wav, Base64.NO_WRAP))
      this@DeskVoice.listen()
    }
    override fun over() { mouth.stop(); emit("hearing", "") }
    override fun broke() { if (open) { close(); emit("error", "The microphone stopped. Try again.") } }
  })

  fun start() {
    VoiceService.desk = this
    context.startForegroundService(Intent(context, VoiceService::class.java))
    ears.start()
    scope.launch { kotlinx.coroutines.delay(HOUR_MS); finish() }
    listen()
    emit("listening", "")
  }

  private fun listen() { ears.listen(ALWAYS) }

  suspend fun play(wav: String, last: Boolean): Boolean {
    if (!open || ears.hearing) return false
    ears.guard()
    emit("speaking", "")
    val whole = mouth.play(Base64.decode(wav, Base64.DEFAULT))
    if (open && last && whole) rested()
    return whole
  }

  /** Android's own voice, when the computer sends none. */
  fun say(text: String) {
    saying?.cancel()
    saying = scope.launch {
      ears.rest()
      emit("speaking", "")
      spare.say(text)
      rested()
    }
  }

  private fun rested() {
    if (!open) return
    if (!ears.keeping) listen()
    emit("listening", "")
  }

  fun interrupt() {
    mouth.stop()
    saying?.cancel()
    spare.stop()
    rested()
  }

  fun finish() {
    if (!open) return
    close()
    emit("ended", "")
  }

  fun close() {
    if (!open) return
    open = false
    scope.cancel()
    mouth.stop()
    spare.close()
    ears.close()
    if (VoiceService.desk === this) {
      VoiceService.desk = null
      context.stopService(Intent(context, VoiceService::class.java))
    }
  }
}
