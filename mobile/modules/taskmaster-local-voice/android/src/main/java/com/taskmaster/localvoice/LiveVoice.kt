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
    recognizer = SpeechRecognizer.createOnDeviceSpeechRecognizer(context).also { it.setRecognitionListener(this) }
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
        speaking = ""
        emit("listening", "")
      }
    }
  }

  fun speak(text: String) {
    speaking = normalize(text)
    if (engine?.speak(text.take(3000), TextToSpeech.QUEUE_FLUSH, null, (++utterance).toString()) != TextToSpeech.SUCCESS) {
      fail("Could not play the reply.")
    } else emit("speaking", "")
  }

  fun interrupt() {
    utterance++
    engine?.stop()
    speaking = ""
  }

  fun close() {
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

  private fun listen(delay: Long = 120) {
    main.postDelayed({ recognizer?.startListening(request) }, delay)
  }

  private fun normalize(text: String) = text.lowercase().replace(Regex("[^\\p{L}\\p{N}]+"), " ").trim()

  private fun receive(bundle: Bundle?, final: Boolean) {
    if (recognizer == null) return
    val text = bundle?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull()?.trim().orEmpty()
    val words = normalize(text)
    // Compare only recognition results, never individual audio frames.
    if (words.isNotEmpty() && !speaking.contains(words)) {
      if (speaking.isNotEmpty()) interrupt()
      emit(if (final) "turn" else "partial", text)
    }
    if (final) listen()
  }

  override fun onError(error: Int) {
    if (recognizer == null) return
    when (error) {
      SpeechRecognizer.ERROR_NO_MATCH, SpeechRecognizer.ERROR_SPEECH_TIMEOUT -> listen()
      SpeechRecognizer.ERROR_RECOGNIZER_BUSY -> if (++failures <= 3) listen(500) else fail("Microphone busy. Try again.")
      else -> fail("Offline recognition stopped ($error). Check your microphone and installed language.")
    }
  }
  override fun onReadyForSpeech(params: Bundle?) {
    failures = 0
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
