package com.taskmaster.localvoice

import android.media.*
import android.media.audiofx.AcousticEchoCanceler
import okhttp3.*
import okio.ByteString
import okio.ByteString.Companion.toByteString
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread

private class VoiceOpus {
  companion object { init { System.loadLibrary("taskmaster_opus") } }
  private external fun create(): Long
  private external fun destroy(handle: Long)
  private external fun convert(handle: Long, encode: Boolean, input: ByteArray, output: ByteArray): Boolean
  private var handle = create().also { check(it != 0L) }
  @Synchronized fun process(encode: Boolean, input: ByteArray, output: ByteArray) =
    convert(handle, encode, input, output)
  @Synchronized fun close() { destroy(handle); handle = 0 }
}

/** PCM never crosses the JS bridge. Capture and playback run on separate threads. */
class DuplexCall(private val emit: (String, String) -> Unit) : WebSocketListener() {
  companion object {
    private const val RATE = 24000
    private const val FRAME = 3840
    private val client = OkHttpClient.Builder()
      .followRedirects(false).followSslRedirects(false)
      .retryOnConnectionFailure(false).readTimeout(100, TimeUnit.SECONDS).build()
  }

  private lateinit var codec: VoiceOpus
  private val playback = ByteArray(FRAME)
  private val closed = AtomicBoolean()
  private val pending = AtomicInteger()
  private var socket: WebSocket? = null
  private var speaker: AudioTrack? = null
  private var mic: AudioRecord? = null
  private var echo: AcousticEchoCanceler? = null

  @Synchronized fun start(url: String, authorization: String) {
    val request = Request.Builder().url(url).header("Authorization", authorization)
      .header("X-Taskmaster-Audio", "opus-v1").build()
    require(request.isHttps || request.url.host in setOf("localhost", "127.0.0.1", "::1")) {
      "Connect to your computer over HTTPS to stream audio."
    }
    socket = client.newWebSocket(request, this)
  }

  @Synchronized override fun onMessage(webSocket: WebSocket, text: String) {
    if (closed.get()) return
    if (text == "ready") {
      close("Update the computer daemon and PersonaPlex worker for Opus calls.")
      return
    }
    if (text != "opus-v1" || mic != null) {
      close("PersonaPlex could not start. Check free GPU memory on your computer.")
      return
    }
    try {
      codec = VoiceOpus()
      val format = AudioFormat.ENCODING_PCM_16BIT
      val input = AudioFormat.CHANNEL_IN_MONO
      val output = AudioFormat.CHANNEL_OUT_MONO
      val track = AudioTrack.Builder()
        .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
          .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
        .setAudioFormat(AudioFormat.Builder().setSampleRate(RATE).setChannelMask(output).setEncoding(format).build())
        .setBufferSizeInBytes(maxOf(FRAME * 2, AudioTrack.getMinBufferSize(RATE, output, format))).build()
      speaker = track
      val recorder = AudioRecord(MediaRecorder.AudioSource.VOICE_COMMUNICATION, RATE, input, format,
        maxOf(FRAME * 3, AudioRecord.getMinBufferSize(RATE, input, format)))
      mic = recorder
      if (AcousticEchoCanceler.isAvailable()) {
        echo = AcousticEchoCanceler.create(recorder.audioSessionId)?.apply { enabled = true }
      }
      track.play()
      recorder.startRecording()
      check(recorder.recordingState == AudioRecord.RECORDSTATE_RECORDING)
      emit("duplex", "")
      thread(name = "Taskmaster microphone") { capture(recorder, webSocket) }
    } catch (_: Exception) {
      close("Could not open simultaneous microphone and playback. Check audio permissions.")
    }
  }

  private fun capture(recorder: AudioRecord, webSocket: WebSocket) {
    val frame = ByteArray(FRAME)
    val wire = ByteArray(320)
    try {
      // 12.5 ticks/s × one call. Cap queued audio at six ticks even if inference stalls.
      while (!closed.get()) {
        val n = recorder.read(frame, 0, FRAME, AudioRecord.READ_BLOCKING)
        if (closed.get()) return
        if (n != FRAME) { close("Microphone disconnected."); return }
        check(codec.process(true, frame, wire))
        if (pending.incrementAndGet() > 6 || !webSocket.send(wire.toByteString())) {
          close("Audio fell behind. Check your connection or use Go live.")
          return
        }
      }
    } catch (_: Exception) { close("Audio capture interrupted.") }
  }

  override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
    if (closed.get()) return
    try {
      check(bytes.size == 320 && pending.decrementAndGet() >= 0)
      check(codec.process(false, bytes.toByteArray(), playback))
      check(speaker?.write(playback, 0, FRAME, AudioTrack.WRITE_BLOCKING) == FRAME)
    } catch (_: Exception) { close("Audio playback interrupted.") }
  }

  override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
    close(when (response?.code) {
      401, 403 -> "Pair this phone with the computer again."
      409 -> "A call is already running on this computer."
      503 -> "Install the PersonaPlex worker on this computer."
      else -> "Could not reach PersonaPlex. Check the direct connection and daemon version."
    })
  }
  override fun onClosing(webSocket: WebSocket, code: Int, reason: String) = close("Voice call ended.")

  @Synchronized fun close(error: String? = null) {
    if (!closed.compareAndSet(false, true)) return
    socket?.cancel()
    if (::codec.isInitialized) codec.close()
    runCatching { mic?.stop() }
    echo?.release()
    mic?.release()
    runCatching { speaker?.pause() }
    speaker?.release()
    if (error != null) emit("error", error)
  }
}
