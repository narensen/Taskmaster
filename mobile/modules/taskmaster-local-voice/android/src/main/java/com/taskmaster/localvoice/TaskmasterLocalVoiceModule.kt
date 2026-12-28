package com.taskmaster.localvoice

import android.app.AlarmManager
import android.content.Intent
import android.provider.AlarmClock
import expo.modules.kotlin.functions.Coroutine
import expo.modules.kotlin.functions.Queues
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import expo.modules.kotlin.Promise
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread
import kotlin.math.sqrt

/**
 * Local Android speech module backed by sherpa-onnx AAR classes when present in the dev build
 * (`OfflineTts` Kokoro-82M, `OnlineRecognizer` Zipformer int8, `Vad` Silero VAD) plus
 * low-latency 16 kHz AudioRecord capture & AudioTrack playback with <150 ms barge-in.
 */
class TaskmasterLocalVoiceModule : Module() {
  private var offer: CloudVoice? = null
  private var duplex: DuplexCall? = null
  private var live: LiveVoice? = null
  private var desk: DeskVoice? = null
  @Volatile private var launch: Intent? = null
  private val listening = AtomicBoolean(false)
  private val speaking = AtomicBoolean(false)
  @Volatile private var audioTrack: AudioTrack? = null
  @Volatile private var audioRecord: AudioRecord? = null

  private fun modelsRoot(): File {
    val ctx = appContext.reactContext ?: throw IllegalStateException("React context unavailable")
    return File(ctx.filesDir, "taskmaster-models")
  }

  private fun apart(promise: Promise, work: () -> Any?) {
    thread(start = true) {
      try {
        promise.resolve(work())
      } catch (t: Throwable) {
        promise.reject("UPDATE_ERR", t.message ?: "The update did not work", t)
      }
    }
  }

  private fun hasSherpaClass(name: String): Boolean =
    try {
      Class.forName(name)
      true
    } catch (_: Throwable) {
      false
    }

  override fun definition() = ModuleDefinition {
    Name("TaskmasterLocalVoice")

    Events("onVoiceLevel", "onInterimText", "onBargeIn", "onLiveVoice", "onLaunch", "onInstall")

    OnNewIntent {
      if (Launches.ours(it)) {
        launch = it
        sendEvent("onLaunch", emptyMap<String, Any>())
      }
    }

    AsyncFunction("openRoad") { id: String, relay: String?, near: List<String> ->
      PhoneRoads.of(requireNotNull(appContext.reactContext)).open(id, relay, near)
    }
    AsyncFunction("roadState") { id: String ->
      PhoneRoads.state(id)?.let { (straight, ms) -> mapOf("straight" to straight, "ms" to ms.toDouble()) }
    }
    OnActivityEntersForeground {
      PhoneRoads.foreground()
      appContext.reactContext?.let { Notices.inFront(it, true) }
    }
    OnActivityEntersBackground {
      PhoneRoads.background()
      appContext.reactContext?.let { Notices.inFront(it, false) }
      NoticeService.running?.run { stirred(); nudge() }
    }

    // Whom to listen to while the app is closed, as JSON. Nothing ends the listening.
    AsyncFunction("followNotes") { wishes: String? ->
      val context = requireNotNull(appContext.reactContext)
      Notices.keep(context, wishes)
      NoticeService.match(context)
    }
    AsyncFunction("notesState") {
      val context = requireNotNull(appContext.reactContext)
      mapOf("allowed" to Notices.allowed(context), "battery" to Background.free(context), "fullScreen" to Calls.fullScreen(context), "data" to Background.data(context), "maker" to Background.maker(context))
    }
    AsyncFunction("askFullScreen") {
      val context = requireNotNull(appContext.reactContext)
      if (android.os.Build.VERSION.SDK_INT >= 34) {
        context.startActivity(Intent(android.provider.Settings.ACTION_MANAGE_APP_USE_FULL_SCREEN_INTENT, android.net.Uri.fromParts("package", context.packageName, null)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
      }
    }
    // Android's page for whatever still holds this app back: "data", "maker" or "limits". False when there is none.
    AsyncFunction("askBackground") { what: String -> Background.ask(requireNotNull(appContext.reactContext), what) }
    // Talk: a call the person starts. `host` is one entry of what `followNotes` takes, as JSON.
    AsyncFunction("startTalk") { host: String, bot: String, name: String ->
      Calls.talk(requireNotNull(appContext.reactContext), Followed(org.json.JSONObject(host)), bot, name)
    }.runOnQueue(Queues.MAIN)
    // How the bots look, for notifications and calls.
    AsyncFunction("keepFace") { bot: String, colour: String, picture: String ->
      Faces.keep(requireNotNull(appContext.reactContext), bot, colour, picture)
    }
    AsyncFunction("tryCall") { host: String, bot: String, name: String ->
      val context = requireNotNull(appContext.reactContext)
      val to = Notices.kept(context)?.hosts?.let { all -> all.find { it.id == host } ?: all.firstOrNull() }
      Calls.tryNow(context, checkNotNull(to) { "Pair this phone with your computer first." }, bot, name)
    }.runOnQueue(Queues.MAIN)
    AsyncFunction("notesSettings") {
      val context = requireNotNull(appContext.reactContext)
      val page = if (android.os.Build.VERSION.SDK_INT >= 26) Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(android.provider.Settings.EXTRA_APP_PACKAGE, context.packageName)
        else Intent(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS, android.net.Uri.fromParts("package", context.packageName, null))
      context.startActivity(page.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }

    // The app keeps clear of Android's own bar at the bottom, so that bar shows a colour, and black if nobody says which.
    AsyncFunction("barColour") { hex: String, darkIcons: Boolean ->
      appContext.currentActivity?.window?.let { window ->
        @Suppress("DEPRECATION")
        window.navigationBarColor = android.graphics.Color.parseColor(hex)
        if (android.os.Build.VERSION.SDK_INT >= 29) window.isNavigationBarContrastEnforced = false
        androidx.core.view.WindowInsetsControllerCompat(window, window.decorView).isAppearanceLightNavigationBars = darkIcons
      }
      Unit
    }.runOnQueue(Queues.MAIN)

    ownParts({ requireNotNull(appContext.reactContext) }, ::apart) { sendEvent("onInstall", mapOf("problem" to it)) }

    AsyncFunction("takeLaunch") {
      val activity = appContext.currentActivity
      val intent = launch ?: activity?.intent
      launch = null
      if (intent == null || !Launches.ours(intent)) return@AsyncFunction null
      // Taken once. Opening the app again from the recent ones must not share the same thing twice.
      activity?.intent = Intent(Intent.ACTION_MAIN)
      Launches.read(requireNotNull(appContext.reactContext), intent)
    }

    AsyncFunction("setShortcuts") { bots: List<Map<String, String>> ->
      Launches.shortcuts(requireNotNull(appContext.reactContext), bots)
    }

    AsyncFunction("cloudOffer") {
      val cloud = CloudVoice()
      offer = cloud
      live?.close()
      live = null
      desk?.close()
      desk = null
      duplex?.close()
      duplex = DuplexCall(requireNotNull(appContext.reactContext), cloud) { kind, text ->
        sendEvent("onLiveVoice", mapOf("kind" to kind, "text" to text))
      }
      duplex?.foreground()
      cloud.offer()
    }.runOnQueue(Queues.MAIN)
    AsyncFunction("startCloud") { url: String, topic: String, peer: String ->
      val cloud = requireNotNull(offer)
      offer = null
      cloud.configure(topic, peer)
      duplex?.startCloud(url)
    }.runOnQueue(Queues.MAIN)

    AsyncFunction("startDuplex") { url: String, authorization: String ->
      live?.close()
      live = null
      desk?.close()
      desk = null
      duplex?.close()
      duplex = DuplexCall(requireNotNull(appContext.reactContext), null) { kind, text ->
        sendEvent("onLiveVoice", mapOf("kind" to kind, "text" to text))
      }
      duplex?.start(url, authorization)
    }.runOnQueue(Queues.MAIN)

    // Talk with the computer's own ears and voice: this phone only finds where a sentence begins and ends.
    AsyncFunction("startDesk") {
      duplex?.close()
      duplex = null
      live?.close()
      live = null
      desk?.close()
      desk = DeskVoice(requireNotNull(appContext.reactContext)) { kind, text ->
        sendEvent("onLiveVoice", mapOf("kind" to kind, "text" to text))
      }
      try { desk?.start() } catch (e: Exception) { desk?.close(); desk = null; throw e }
    }.runOnQueue(Queues.MAIN)
    // True when it was said to its end. False when the person talks, or stopped it.
    AsyncFunction("playDesk") Coroutine { wav: String, last: Boolean -> desk?.play(wav, last) ?: false }

    AsyncFunction("startLive") {
      duplex?.close()
      duplex = null
      desk?.close()
      desk = null
      live?.close()
      live = LiveVoice(requireNotNull(appContext.reactContext)) { kind, text ->
        sendEvent("onLiveVoice", mapOf("kind" to kind, "text" to text))
      }
      live?.start()
    }.runOnQueue(Queues.MAIN)

    AsyncFunction("endLive") {
      offer = null
      duplex?.close()
      duplex = null
      live?.close()
      live = null
      desk?.close()
      desk = null
    }.runOnQueue(Queues.MAIN)
    AsyncFunction("interruptLive") { live?.interrupt(); desk?.interrupt() }.runOnQueue(Queues.MAIN)
    AsyncFunction("sayLive") { text: String -> live?.speak(text); desk?.say(text) }.runOnQueue(Queues.MAIN)

    OnDestroy {
      duplex?.close()
      val current = live
      desk?.close()
      android.os.Handler(android.os.Looper.getMainLooper()).post { current?.close() }
    }

    AsyncFunction("openClock") { hour: Int, minute: Int, seconds: Int, label: String ->
      val action = if (seconds > 0) AlarmClock.ACTION_SET_TIMER else AlarmClock.ACTION_SET_ALARM
      val intent = Intent(action).apply {
        if (seconds > 0) putExtra(AlarmClock.EXTRA_LENGTH, seconds)
        else {
          putExtra(AlarmClock.EXTRA_HOUR, hour)
          putExtra(AlarmClock.EXTRA_MINUTES, minute)
        }
        putExtra(AlarmClock.EXTRA_MESSAGE, label)
        putExtra(AlarmClock.EXTRA_SKIP_UI, false)
      }
      requireNotNull(appContext.currentActivity).startActivity(intent)
    }.runOnQueue(Queues.MAIN)

    AsyncFunction("nextAlarm") {
      requireNotNull(appContext.reactContext).getSystemService(AlarmManager::class.java).nextAlarmClock?.triggerTime?.toDouble()
    }

    AsyncFunction("getStatus") {
      val root = modelsRoot()
      val asrDir = File(root, "asr")
      val vadFile = File(root, "vad/silero_vad.onnx")
      val kokoroDir = File(root, "kokoro")
      val hasSherpa = hasSherpaClass("com.k2fsa.sherpa.onnx.OnlineRecognizer")
      val sttReady = hasSherpa && (asrDir.listFiles()?.isNotEmpty() == true)
      val vadReady = hasSherpaClass("com.k2fsa.sherpa.onnx.Vad") && vadFile.isFile
      val ttsReady = hasSherpaClass("com.k2fsa.sherpa.onnx.OfflineTts") && (kokoroDir.listFiles()?.isNotEmpty() == true)
      mapOf(
        "nativeModule" to true,
        "sherpaLinked" to hasSherpa,
        "sttReady" to sttReady,
        "vadReady" to vadReady,
        "ttsReady" to ttsReady,
        "modelsDir" to root.absolutePath,
      )
    }

    AsyncFunction("downloadModelFile") { urlStr: String, relPath: String, promise: Promise ->
      thread(start = true) {
        try {
          val dest = File(modelsRoot(), relPath)
          dest.parentFile?.mkdirs()
          val tmp = File(dest.parentFile, "${dest.name}.tmp")
          val conn = URL(urlStr).openConnection() as HttpURLConnection
          conn.connectTimeout = 15000
          conn.readTimeout = 60000
          conn.inputStream.use { input ->
            tmp.outputStream().use { out -> input.copyTo(out) }
          }
          if (!tmp.renameTo(dest)) {
            tmp.copyTo(dest, overwrite = true)
            tmp.delete()
          }
          promise.resolve(mapOf("ok" to true, "path" to dest.absolutePath, "bytes" to dest.length()))
        } catch (t: Throwable) {
          promise.reject("DOWNLOAD_ERR", t.message ?: "model download failed", t)
        }
      }
    }

    Function("stopSpeaking") {
      speaking.set(false)
      try {
        audioTrack?.pause()
        audioTrack?.flush()
        audioTrack?.stop()
        audioTrack?.release()
      } catch (_: Throwable) {
      } finally {
        audioTrack = null
      }
      true
    }

    AsyncFunction("playPcmFloat") { samples: List<Double>, sampleRate: Int, promise: Promise ->
      speaking.set(true)
      thread(start = true) {
        try {
          val pcm = ShortArray(samples.size) { i ->
            (samples[i].coerceIn(-1.0, 1.0) * 32767.0).toInt().toShort()
          }
          val minBuf = AudioTrack.getMinBufferSize(
            sampleRate,
            AudioFormat.CHANNEL_OUT_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
          )
          val track = AudioTrack(
            AudioAttributes.Builder()
              .setUsage(AudioAttributes.USAGE_ASSISTANT)
              .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
              .build(),
            AudioFormat.Builder()
              .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
              .setSampleRate(sampleRate)
              .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
              .build(),
            maxOf(minBuf, pcm.size * 2),
            AudioTrack.MODE_STREAM,
            AudioManager.AUDIO_SESSION_ID_GENERATE,
          )
          audioTrack = track
          track.play()
          var offset = 0
          val step = 1024
          while (speaking.get() && offset < pcm.size) {
            val count = minOf(step, pcm.size - offset)
            track.write(pcm, offset, count)
            offset += count
          }
          speaking.set(false)
          track.stop()
          track.release()
          audioTrack = null
          promise.resolve(mapOf("interrupted" to (offset < pcm.size)))
        } catch (t: Throwable) {
          speaking.set(false)
          promise.reject("PLAY_ERR", t.message ?: "playback failed", t)
        }
      }
    }

    Function("startVadMonitor") { silenceEndpointMs: Int ->
      if (listening.getAndSet(true)) return@Function true
      thread(start = true) {
        val sampleRate = 16000
        val minBuf = AudioRecord.getMinBufferSize(
          sampleRate,
          AudioFormat.CHANNEL_IN_MONO,
          AudioFormat.ENCODING_PCM_16BIT,
        )
        val rec = AudioRecord(
          MediaRecorder.AudioSource.VOICE_COMMUNICATION,
          sampleRate,
          AudioFormat.CHANNEL_IN_MONO,
          AudioFormat.ENCODING_PCM_16BIT,
          maxOf(minBuf, 4096),
        )
        audioRecord = rec
        val buf = ShortArray(512) // 32 ms @ 16kHz
        var heardSpeech = false
        var silenceMs = 0
        try {
          rec.startRecording()
          while (listening.get()) {
            val n = rec.read(buf, 0, buf.size)
            if (n <= 0) continue
            var sum = 0.0
            for (i in 0 until n) {
              val v = buf[i] / 32768.0
              sum += v * v
            }
            val rms = sqrt(sum / n)
            sendEvent("onVoiceLevel", mapOf("level" to minOf(1.0, rms * 4.5)))
            if (rms > 0.035) {
              if (speaking.get()) {
                speaking.set(false)
                audioTrack?.pause()
                audioTrack?.flush()
                sendEvent("onBargeIn", mapOf("rms" to rms))
              }
              heardSpeech = true
              silenceMs = 0
            } else if (heardSpeech) {
              silenceMs += 32
              if (silenceMs >= silenceEndpointMs) {
                listening.set(false)
              }
            }
          }
        } catch (_: Throwable) {
        } finally {
          try {
            rec.stop()
            rec.release()
          } catch (_: Throwable) {
          }
          audioRecord = null
        }
      }
      true
    }

    Function("stopVadMonitor") {
      listening.set(false)
      true
    }
  }
}
