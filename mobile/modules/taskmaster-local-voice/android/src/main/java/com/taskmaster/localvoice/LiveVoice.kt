package com.taskmaster.localvoice

import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import java.util.Locale

/** One foreground conversation. All recognizer operations run on the main looper. */
class LiveVoice(private val context: Context, private val emit: (String, String) -> Unit) : RecognitionListener {
  private val main = Handler(Looper.getMainLooper())
  private var recognizer: SpeechRecognizer? = null
  private var engine: TextToSpeech? = null
  private var utterance = 0
  private var speaking = ""
  private var failures = 0
  private var accepting = false
  // TTS may be audible to the microphone. While it plays, recognition can
  // only silence playback. Drop that entire recognition turn before resuming.
  private fun resumeAfterSpeech() {
    accepting = false
    recognizer?.cancel()
    speaking = ""
    listen(250)
  }
  private val request = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
    putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
    putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
    putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true)
    putExtra(RecognizerIntent.EXTRA_LANGUAGE, Locale.getDefault().toLanguageTag())
  }

  fun start() {
    check(Build.VERSION.SDK_INT >= 31 && SpeechRecognizer.isOnDeviceRecognitionAvailable(context)) {
      "On-device speech recognition is unavailable. Install your offline speech language."
    }
    VoiceService.assistant = this
    try {
      context.startForegroundService(Intent(context, VoiceService::class.java))
      main.postDelayed({ finish() }, 3600000L)
      recognizer = SpeechRecognizer.createOnDeviceSpeechRecognizer(context).also { it.setRecognitionListener(this) }
    } catch (e: Exception) { close(); throw e }
    engine = TextToSpeech(context) { status ->
      main.post {
        val tts = engine ?: return@post
        val voice = tts.voices?.firstOrNull { !it.isNetworkConnectionRequired && it.locale == Locale.getDefault() }
          ?: tts.voices?.firstOrNull { !it.isNetworkConnectionRequired && it.locale.language == Locale.getDefault().language }
        if (status != TextToSpeech.SUCCESS || voice == null || tts.setVoice(voice) == TextToSpeech.ERROR) {
          fail("Install an offline text-to-speech voice for your phone language.")
          return@post
        }
        tts.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
          override fun onStart(id: String) {}
          override fun onDone(id: String) = finished(id)
          override fun onError(id: String) = finished(id)
        })
        listen()
      }
    }
  }

  private fun finished(id: String) {
    main.post {
      if (engine != null && id == utterance.toString()) {
        resumeAfterSpeech()
      }
    }
  }

  fun speak(text: String) {
    speaking = normalize(text).ifEmpty { "speaking" }
    if (engine?.speak(text.take(3000), TextToSpeech.QUEUE_FLUSH, null, (++utterance).toString()) != TextToSpeech.SUCCESS) {
      fail("Could not play the reply.")
    } else emit("speaking", "")
  }

  fun interrupt() {
    val resume = speaking.isNotEmpty()
    utterance++
    engine?.stop()
    if (resume && recognizer != null) resumeAfterSpeech() else speaking = ""
  }

  fun finish() {
    close()
    emit("ended", "")
  }

  fun close() {
    if (VoiceService.assistant === this) {
      VoiceService.assistant = null
      context.stopService(Intent(context, VoiceService::class.java))
    }
    main.removeCallbacksAndMessages(null)
    recognizer?.destroy()
    recognizer = null
    interrupt()
    engine?.shutdown()
    engine = null
  }

  private fun fail(message: String) {
    close()
    emit("error", message)
  }

  private val restart = Runnable { recognizer?.startListening(request) }
  private fun listen(delay: Long = 120) {
    main.removeCallbacks(restart)
    main.postDelayed(restart, delay)
  }

  private fun normalize(text: String) = text.lowercase().replace(Regex("[^\\p{L}\\p{N}]+"), " ").trim()

  private fun receive(bundle: Bundle?, final: Boolean) {
    if (recognizer == null || !accepting) return
    val text = bundle?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull()?.trim().orEmpty()
    val words = normalize(text)
    // One recognition result × three fixed phrases, never per audio frame.
    if (speaking.isNotEmpty()) {
      if (words in setOf("interrupt", "stop talking", "hold on") && !speaking.contains(words)) interrupt()
      else if (final) listen()
      return
    }
    if (words.isNotEmpty()) {
      emit(if (final) "turn" else "partial", text)
    }
    if (final) listen()
  }

  override fun onError(error: Int) {
    if (recognizer == null) return
    if (speaking.isNotEmpty()) { listen(400); return }
    if (!accepting && error == SpeechRecognizer.ERROR_CLIENT) return
    when (error) {
      SpeechRecognizer.ERROR_NO_MATCH, SpeechRecognizer.ERROR_SPEECH_TIMEOUT -> listen()
      SpeechRecognizer.ERROR_RECOGNIZER_BUSY -> if (++failures <= 3) listen(500) else fail("Microphone busy. Try again.")
      else -> fail("Offline recognition stopped ($error). Check your microphone and installed language.")
    }
  }
  override fun onReadyForSpeech(params: Bundle?) {
    failures = 0
    accepting = true
    if (speaking.isEmpty()) emit("listening", "")
  }
  override fun onResults(results: Bundle?) = receive(results, true)
  override fun onPartialResults(partialResults: Bundle?) = receive(partialResults, false)
  override fun onBeginningOfSpeech() {}
  override fun onEndOfSpeech() {}
  override fun onRmsChanged(rmsdB: Float) {}
  override fun onBufferReceived(buffer: ByteArray?) {}
  override fun onEvent(eventType: Int, params: Bundle?) {}
}
