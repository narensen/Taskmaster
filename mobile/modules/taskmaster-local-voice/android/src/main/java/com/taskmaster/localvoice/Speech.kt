package com.taskmaster.localvoice

import android.annotation.SuppressLint
import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.NoiseSuppressor
import android.os.Bundle
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.Locale
import kotlin.concurrent.thread
import kotlin.coroutines.resume
import kotlin.math.sqrt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.isActive
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext

/** The microphone of one conversation. It stays open, so an answer is heard from its first word. All calls back come from its own thread. */
internal class Ears(private val playing: () -> Float, private val told: Told) {
  interface Told {
    fun level(level: Float)
    fun began() {}
    /** An utterance has ended: 16 kHz, one channel, as a WAV. */
    fun heard(wav: ByteArray)
    /** Nobody spoke for the time that was given. */
    fun quiet() {}
    /** The person talks over the bot. What they say is being kept. */
    fun over() {}
    fun broke()
  }

  private companion object {
    const val BEFORE = 16
    const val PAUSE_MS = 900
    const val LONGEST = 30 * 50
    const val KEPT = 45
  }

  private enum class Mode { OFF, LISTEN, OVER }

  private val lock = Any()
  private var mode = Mode.OFF
  private var gate = SpeechGate()
  private var pcm = ArrayDeque<ShortArray>()
  private var dropped = 0L
  private var patience = 0L
  private var hits = 0
  /** How loud the bot is in this microphone, learned while it speaks. */
  private var echo = 0f
  private var learned = 0
  @Volatile private var open = false
  @Volatile var muted = false

  @SuppressLint("MissingPermission")
  fun start() {
    val smallest = AudioRecord.getMinBufferSize(SpeechGate.RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
    val mic = AudioRecord(MediaRecorder.AudioSource.VOICE_COMMUNICATION, SpeechGate.RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(smallest, SpeechGate.FRAME * 16))
    check(mic.state == AudioRecord.STATE_INITIALIZED) { mic.release(); "The microphone could not be opened." }
    val cleaners = listOfNotNull(
      if (AcousticEchoCanceler.isAvailable()) AcousticEchoCanceler.create(mic.audioSessionId)?.apply { enabled = true } else null,
      if (NoiseSuppressor.isAvailable()) NoiseSuppressor.create(mic.audioSessionId)?.apply { enabled = true } else null,
    )
    open = true
    thread(name = "Taskmaster ears") {
      try {
        mic.startRecording()
        val frame = ShortArray(SpeechGate.FRAME)
        while (open) {
          val n = mic.read(frame, 0, frame.size, AudioRecord.READ_BLOCKING)
          if (!open) break
          if (n != frame.size) { told.broke(); break }
          if (muted) frame.fill(0)
          take(frame)
        }
      } catch (_: Exception) {
        if (open) told.broke()
      } finally {
        cleaners.forEach { it.release() }
        runCatching { mic.stop() }
        mic.release()
      }
    }
  }

  fun listen(patienceMs: Long) = synchronized(lock) { fresh(Mode.LISTEN); patience = patienceMs }
  /** While the bot speaks: only notices a person who talks over it. */
  fun guard() = synchronized(lock) { fresh(Mode.OVER) }
  fun rest() = synchronized(lock) { fresh(Mode.OFF) }
  /** What the person says is being kept right now. */
  val keeping get() = synchronized(lock) { mode == Mode.LISTEN }
  /** They are in the middle of a sentence. */
  val hearing get() = synchronized(lock) { mode == Mode.LISTEN && gate.heard }
  fun close() { open = false }

  private fun fresh(next: Mode) {
    mode = next
    gate = SpeechGate()
    pcm = ArrayDeque()
    dropped = 0
    hits = 0
  }

  private fun take(frame: ShortArray) {
    var then: (() -> Unit)? = null
    synchronized(lock) {
      if (mode == Mode.OFF) return
      val before = gate.heard
      gate.push(frame)
      pcm.addLast(frame.copyOf())
      if (mode == Mode.OVER) {
        if (pcm.size > KEPT) { pcm.removeFirst(); dropped++ }
        if (over()) {
          mode = Mode.LISTEN
          patience = 4000
          then = { told.over() }
        }
      } else {
        then = when {
          !gate.heard && gate.samples * 1000 / SpeechGate.RATE > patience && !muted -> { mode = Mode.OFF; { told.quiet() } }
          !gate.heard -> { if (pcm.size > 200) { pcm.removeFirst(); dropped++ }; null }
          gate.silenceMs >= PAUSE_MS || pcm.size > LONGEST -> { val wav = cut(); mode = Mode.OFF; { told.heard(wav) } }
          !before -> { { told.began() } }
          else -> null
        }
      }
    }
    told.level(if (mode == Mode.LISTEN) gate.level else 0f)
    then?.invoke()
  }

  /** As `InterruptGate` in `web/src/voiceGate.ts`: only a voice well above the bot's own echo counts. */
  private fun over(): Boolean {
    val out = playing()
    val ratio = if (out > 0.008f) gate.rms / out else 0f
    val learning = learned < 25
    learned++
    val hit = !learning && !muted && gate.voiced && gate.rms > maxOf(0.016f, echo * out * 2)
    if (!hit && ratio > 0) {
      val now = minOf(ratio, 2f)
      echo = if (learning || ratio < echo) maxOf(echo * 0.998f, now) else echo + (now - echo) * 0.03f
    }
    hits = if (hit) hits + 1 else maxOf(0, hits - 1)
    return hits >= 6
  }

  private fun cut(): ByteArray {
    val from = ((gate.start / SpeechGate.FRAME) - dropped - BEFORE).coerceAtLeast(0).toInt()
    val to = ((gate.end / SpeechGate.FRAME) - dropped + BEFORE).toInt().coerceAtMost(pcm.size)
    val kept = pcm.subList(from, maxOf(from, to))
    val bytes = kept.size * SpeechGate.FRAME * 2
    val out = ByteBuffer.allocate(44 + bytes).order(ByteOrder.LITTLE_ENDIAN)
    out.put("RIFF".toByteArray()).putInt(36 + bytes).put("WAVEfmt ".toByteArray()).putInt(16).putShort(1).putShort(1)
      .putInt(SpeechGate.RATE).putInt(SpeechGate.RATE * 2).putShort(2).putShort(16).put("data".toByteArray()).putInt(bytes)
    kept.forEach { frame -> frame.forEach { out.putShort(it) } }
    return out.array()
  }
}

/** Plays one WAV after the other, and knows how loud it is right now. */
internal class Mouth(private val usage: Int) {
  @Volatile var loudness = 0f; private set
  @Volatile private var cut = false

  fun stop() { cut = true }

  /** Ends when the last sound is out, or at once after `stop`. False when it was cut off. */
  suspend fun play(wav: ByteArray): Boolean = withContext(Dispatchers.IO) {
    cut = false
    val sound = ByteBuffer.wrap(wav).order(ByteOrder.LITTLE_ENDIAN)
    require(wav.size > 44 && String(wav, 0, 4) == "RIFF") { "Not a sound" }
    val rate = sound.getInt(24)
    val channels = sound.getShort(22).toInt()
    require(sound.getShort(34).toInt() == 16 && channels in 1..2) { "Not a sound this can play" }
    var at = 12
    while (at + 8 < wav.size && String(wav, at, 4) != "data") at += 8 + sound.getInt(at + 4).coerceAtLeast(0) + (sound.getInt(at + 4) and 1)
    at += 8
    val shape = if (channels == 1) AudioFormat.CHANNEL_OUT_MONO else AudioFormat.CHANNEL_OUT_STEREO
    val track = AudioTrack.Builder()
      .setAudioAttributes(AudioAttributes.Builder().setUsage(usage).setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
      .setAudioFormat(AudioFormat.Builder().setSampleRate(rate).setChannelMask(shape).setEncoding(AudioFormat.ENCODING_PCM_16BIT).build())
      .setBufferSizeInBytes(maxOf(AudioTrack.getMinBufferSize(rate, shape, AudioFormat.ENCODING_PCM_16BIT), rate * channels / 5)).build()
    try {
      track.play()
      val step = rate / 50 * channels * 2
      val from = at
      while (at + 1 < wav.size && !cut && currentCoroutineContext().isActive) {
        val n = minOf(step, wav.size - at) and 1.inv()
        var sum = 0f
        for (i in at until at + n step 2) { val x = sound.getShort(i) / 32768f; sum += x * x }
        loudness = sqrt(sum / (n / 2).coerceAtLeast(1))
        if (track.write(wav, at, n) < 0) break
        at += n
      }
      if (!cut) {
        track.stop()
        val frames = (at - from) / (2 * channels)
        val until = System.currentTimeMillis() + 1500
        while (!cut && track.playbackHeadPosition < frames && System.currentTimeMillis() < until) Thread.sleep(15)
      }
      !cut
    } finally {
      loudness = 0f
      runCatching { track.pause(); track.flush() }
      track.release()
    }
  }
}

/** Android's own voice, for when the computer sends none. */
internal class SpareVoice(private val context: Context, private val usage: Int) {
  private var engine: TextToSpeech? = null

  private suspend fun ready(): TextToSpeech? = engine ?: suspendCancellableCoroutine { done ->
    var made: TextToSpeech? = null
    made = TextToSpeech(context) { status ->
      val works = made?.takeIf { status == TextToSpeech.SUCCESS }
      works?.language = Locale.getDefault()
      works?.setAudioAttributes(AudioAttributes.Builder().setUsage(usage).setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
      engine = works
      if (done.isActive) done.resume(works)
    }
  }

  suspend fun say(text: String) {
    val voice = withContext(Dispatchers.Main) { ready() } ?: return
    suspendCancellableCoroutine { done ->
      voice.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
        override fun onStart(id: String) {}
        override fun onDone(id: String) { if (done.isActive) done.resume(Unit) }
        override fun onStop(id: String, interrupted: Boolean) { if (done.isActive) done.resume(Unit) }
        @Deprecated("Deprecated in Java") override fun onError(id: String) { if (done.isActive) done.resume(Unit) }
      })
      done.invokeOnCancellation { voice.stop() }
      if (voice.speak(text.take(3000), TextToSpeech.QUEUE_FLUSH, Bundle(), "say") != TextToSpeech.SUCCESS && done.isActive) done.resume(Unit)
    }
  }

  fun stop() { engine?.stop() }
  fun close() { engine?.shutdown(); engine = null }
}

/** Sentences, joined where they are very short, so the first sound comes early. */
internal fun speechPieces(text: String): List<String> {
  val out = mutableListOf<String>()
  Regex("[^.!?…]+[.!?…]*[\"”’)]*\\s*").findAll(text).map { it.value }.forEach { part ->
    if (out.isNotEmpty() && (out.last().length < 25 || part.trim().length < 8)) out[out.size - 1] = out.last() + part else out += part
  }
  return out.map { it.trim() }.filter { it.isNotEmpty() }
}
