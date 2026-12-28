package com.taskmaster.localvoice

import android.annotation.SuppressLint
import android.app.KeyguardManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Person
import android.content.Context
import android.content.Intent
import android.graphics.drawable.Icon
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.RingtoneManager
import android.os.Build
import android.os.PowerManager
import android.util.Base64
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.selects.onTimeout
import kotlinx.coroutines.selects.select
import org.json.JSONArray
import org.json.JSONObject

internal enum class Stage { RINGING, JOINING, SPEAKING, LISTENING, HEARING, THINKING, ENDED }

internal data class CallView(
  val stage: Stage = Stage.RINGING,
  /** What the bot says or said last, and what it understood. */
  val say: String = "",
  val heard: String = "",
  val options: List<String> = emptyList(),
  val muted: Boolean = false,
  val speaker: Boolean = false,
  val since: Long = 0,
)

/** One call from a bot: it rings, the person picks up, and the two talk until one of them hangs up. */
internal class PhoneCall(private val context: Context, val host: Followed, val note: JSONObject, private val scope: CoroutineScope) {
  private companion object {
    const val PATIENCE_MS = 9_000L
    /** While the bot works both may be quiet for about three minutes. */
    const val WORKING_SILENCES = 20
    val PLACES = AudioAttributes.USAGE_VOICE_COMMUNICATION
  }

  private sealed interface Said {
    class Sound(val wav: ByteArray) : Said
    class Words(val text: String) : Said
    /** The bot at work has something to say. */
    class News(val turn: JSONObject) : Said
    data object Nothing : Said
  }

  val bot: String = note.optString("bot")
  val name: String = note.optString("who").ifEmpty { "Taskmaster" }
  private val session = note.optString("call")
  private val line = Line(context, 60)
  private val mouth = Mouth(PLACES)
  private val spare = SpareVoice(context, PLACES)
  private val said = Channel<Said>(Channel.CONFLATED)
  private val news = Channel<JSONObject>(Channel.UNLIMITED)
  /** What the bot at work said, by its key: once is enough, whichever line brought it. */
  private val told = LinkedHashSet<String>()
  /** The bot is at something the person waits for, so a silence does not end the call. */
  @Volatile private var working = false
  private val state = MutableStateFlow(CallView())
  val view: StateFlow<CallView> = state
  /** For the picture only: how loud the one who speaks is. */
  @Volatile var level = 0f; private set
  /** The question got its answer in this call. */
  @Volatile var settled = false; private set
  val pickedUp get() = state.value.since > 0
  private var ears: Ears? = null
  private var talk: Job? = null
  private val audio = context.getSystemService(AudioManager::class.java)
  private var focus: AudioFocusRequest? = null
  private var wasMode = AudioManager.MODE_NORMAL
  private var near: PowerManager.WakeLock? = null

  /** Asked for while it rings, so the bot speaks the moment someone picks up. */
  private val opening: Deferred<Pair<JSONObject, ByteArray?>> = scope.async {
    val open = if (note.optString("kind") == "needs") "" else note.optString("body")
    val first = line.json(host, "/api/phone/call", JSONObject().put("session", session).put("start", true).put("open", open))
    first to speechPieces(first.optString("say")).firstOrNull()?.let { runCatching { voice(it) }.getOrNull() }
  }

  private suspend fun voice(text: String) = line.bytes(host, "/api/computer/voice/speak", JSONObject().put("text", text).put("bot_id", bot))

  fun pickUp() {
    if (state.value.stage != Stage.RINGING) return
    state.update { it.copy(stage = Stage.JOINING, since = System.currentTimeMillis()) }
    talk = scope.launch {
      try {
        prepare()
        coroutineScope {
          val second = launch { follow() }
          converse()
          second.cancel()
        }
      } catch (e: CancellationException) {
        throw e
      } catch (_: Exception) {
        say("I lost the line to your computer. Look into the chat, everything is there.", spareOnly = true)
      }
      delay(350)
      Calls.over(this@PhoneCall)
    }
  }

  @SuppressLint("WakelockTimeout")
  private fun prepare() {
    wasMode = audio.mode
    audio.mode = AudioManager.MODE_IN_COMMUNICATION
    focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
      .setAudioAttributes(AudioAttributes.Builder().setUsage(PLACES).setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build()).build().also { audio.requestAudioFocus(it) }
    val power = context.getSystemService(PowerManager::class.java)
    if (power.isWakeLockLevelSupported(PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK)) {
      near = power.newWakeLock(PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK, "Taskmaster:Near")
    }
    speaker(false)
    ears = Ears({ mouth.loudness }, object : Ears.Told {
      override fun level(level: Float) { if (state.value.stage in listOf(Stage.LISTENING, Stage.HEARING)) this@PhoneCall.level = level }
      override fun began() { state.update { if (it.stage == Stage.LISTENING) it.copy(stage = Stage.HEARING) else it } }
      override fun heard(wav: ByteArray) { said.trySend(Said.Sound(wav)) }
      override fun quiet() { said.trySend(Said.Nothing) }
      override fun over() { mouth.stop(); spare.stop() }
      override fun broke() { scope.launch { Calls.over(this@PhoneCall) } }
    }).also { it.start() }
  }

  /** Once per key. What has none is said anyway. */
  private fun fresh(turn: JSONObject) = turn.optString("news").let { key -> key.isEmpty() || synchronized(told) { told.add(key) } }
  private fun known() = synchronized(told) { JSONArray(told.toList()) }

  /** The second line: it waits for the bot at work while the first one talks. One request at a time, held for 25 seconds. */
  private suspend fun follow() {
    opening.await().first.let(::fresh)
    while (true) {
      val got = try {
        line.json(host, "/api/phone/call", JSONObject().put("session", session).put("listen", true).put("told", known()))
      } catch (e: CancellationException) {
        throw e
      } catch (_: Exception) {
        delay(3_000)
        continue
      }
      // An older computer does not know this line.
      if (!got.has("working") || got.optBoolean("end")) return
      working = got.optBoolean("working")
      if (got.optString("news").isNotEmpty() && fresh(got)) news.send(got)
    }
  }

  /** The person's words, or news when nobody is in the middle of a sentence. */
  @OptIn(ExperimentalCoroutinesApi::class)
  private suspend fun next(): Said {
    while (true) {
      if (ears?.hearing != true) news.tryReceive().getOrNull()?.let { return Said.News(it) }
      select<Said?> {
        said.onReceive { it }
        onTimeout(120) { null }
      }?.let { return it }
    }
  }

  private suspend fun converse() {
    var (turn, sound) = opening.await()
    var silent = 0
    while (true) {
      val question = turn.optString("question")
      val pending = turn.optJSONObject("pending")
      if (turn.optBoolean("settled")) settled = true
      if (turn.has("working")) working = turn.optBoolean("working")
      while (said.tryReceive().isSuccess) { /* words from before this turn */ }
      state.update { it.copy(say = turn.optString("say").ifEmpty { it.say }, options = turn.optJSONArray("options").strings()) }
      val whole = say(turn.optString("say"), first = sound)
      sound = null
      if (turn.optBoolean("end")) return
      // Talked over by the person: the microphone already keeps what they say.
      if (whole || ears?.keeping != true) ears?.listen(PATIENCE_MS)
      state.update { it.copy(stage = Stage.LISTENING) }
      val answer = next()
      ears?.rest()
      level = 0f
      if (answer is Said.News) {
        silent = 0
        turn = answer.turn
        continue
      }
      if (answer is Said.Nothing) {
        silent++
        val patient = working && question.isEmpty()
        if (silent >= if (patient) WORKING_SILENCES else 2) {
          say(if (patient) "I’ll keep at it and tell you in the chat. Bye." else if (question.isEmpty()) "I’ll let you go. Bye." else "I’ll leave the question in the chat for you. Bye.")
          return
        }
        turn = JSONObject().put("say", if (patient) "" else "Are you still there?").put("question", question).put("options", turn.optJSONArray("options")).apply { pending?.let { put("pending", it) } }
        continue
      }
      silent = 0
      state.update { it.copy(stage = Stage.THINKING, heard = if (answer is Said.Words) answer.text else "") }
      val body = JSONObject().put("session", session).put("question", question).put("told", known())
      pending?.let { body.put("pending", it) }
      when (answer) {
        is Said.Words -> body.put("text", answer.text)
        is Said.Sound -> body.put("audio_base64", Base64.encodeToString(answer.wav, Base64.NO_WRAP))
        is Said.News, Said.Nothing -> {}
      }
      turn = line.json(host, "/api/phone/call", body, once = true)
      fresh(turn)
      state.update { it.copy(heard = turn.optString("heard")) }
    }
  }

  /** The bot's own voice from the computer, one piece ahead of the one that plays. False when the person talked over it. */
  private suspend fun say(text: String, first: ByteArray? = null, spareOnly: Boolean = false): Boolean = coroutineScope {
    val pieces = speechPieces(text)
    if (pieces.isEmpty()) return@coroutineScope true
    state.update { it.copy(stage = Stage.SPEAKING, say = text) }
    ears?.guard()
    val watch = launch { while (true) { level = (mouth.loudness * 4).coerceAtMost(1f); delay(33) } }
    fun fetch(i: Int) = async { runCatching { voice(pieces[i]) }.getOrNull() }
    var next: Deferred<ByteArray?>? = when {
      spareOnly -> null
      first != null -> async { first }
      else -> fetch(0)
    }
    var whole = true
    for (i in pieces.indices) {
      val wav = next?.await()
      next = if (!spareOnly && i + 1 < pieces.size) fetch(i + 1) else null
      if (wav != null) {
        whole = mouth.play(wav)
      } else {
        // Nobody knows how loud Android's voice is, so the bot would hear itself as an interruption.
        ears?.rest()
        spare.say(pieces[i])
      }
      if (!whole) break
    }
    next?.cancel()
    watch.cancel()
    level = 0f
    whole
  }

  /** A choice that was tapped. */
  fun choose(text: String) {
    if (talk == null || state.value.stage !in listOf(Stage.SPEAKING, Stage.LISTENING, Stage.HEARING)) return
    scope.launch {
      mouth.stop()
      spare.stop()
      // The turn that speaks throws away older words as it begins, so this comes when it listens.
      repeat(40) { if (state.value.stage == Stage.SPEAKING) delay(25) }
      said.trySend(Said.Words(text))
    }
  }

  fun interrupt() { if (state.value.stage == Stage.SPEAKING) { mouth.stop(); spare.stop() } }

  fun mute() {
    val now = !state.value.muted
    ears?.muted = now
    state.update { it.copy(muted = now) }
  }

  fun speaker(on: Boolean = !state.value.speaker) {
    if (Build.VERSION.SDK_INT >= 31) {
      val all = audio.availableCommunicationDevices
      fun find(vararg types: Int) = types.asSequence().mapNotNull { t -> all.find { it.type == t } }.firstOrNull()
      val to = if (on) find(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER)
        else find(AudioDeviceInfo.TYPE_BLE_HEADSET, AudioDeviceInfo.TYPE_BLUETOOTH_SCO, AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_BUILTIN_EARPIECE)
      if (to != null) runCatching { audio.setCommunicationDevice(to) }
    } else {
      @Suppress("DEPRECATION")
      audio.isSpeakerphoneOn = on
    }
    state.update { it.copy(speaker = on) }
    // Held to the ear, the screen goes dark and a cheek presses nothing.
    near?.let { if (on && it.isHeld) it.release() else if (!on && !it.isHeld) it.acquire(3600_000L) }
  }

  fun close() {
    state.update { it.copy(stage = Stage.ENDED) }
    talk?.cancel()
    opening.cancel()
    mouth.stop()
    spare.close()
    ears?.close()
    if (focus != null) {
      if (Build.VERSION.SDK_INT >= 31) audio.clearCommunicationDevice() else @Suppress("DEPRECATION") { audio.isSpeakerphoneOn = false }
      audio.mode = wasMode
      audio.abandonAudioFocusRequest(focus!!)
      focus = null
    }
    near?.let { if (it.isHeld) it.release() }
    near = null
  }
}

/** The person's own ringtone. Silent and Do Not Disturb hold for it as for any call. */
private class Bell(context: Context) {
  private val how = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_NOTIFICATION_RINGTONE).setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build()
  private val tone = runCatching { RingtoneManager.getRingtone(context, RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE)) }.getOrNull()
  private val loud = context.getSystemService(AudioManager::class.java).ringerMode
  @Suppress("DEPRECATION")
  private val shake = context.getSystemService(Context.VIBRATOR_SERVICE) as android.os.Vibrator
  // Do Not Disturb without calls: Android would still let the vibration through.
  private val calm = context.getSystemService(NotificationManager::class.java).currentInterruptionFilter > NotificationManager.INTERRUPTION_FILTER_ALL

  fun ring() {
    if (calm) return
    if (loud == AudioManager.RINGER_MODE_NORMAL) runCatching {
      tone?.audioAttributes = how
      if (Build.VERSION.SDK_INT >= 28) tone?.isLooping = true
      tone?.play()
    }
    @Suppress("DEPRECATION")
    if (loud != AudioManager.RINGER_MODE_SILENT) runCatching { shake.vibrate(longArrayOf(0, 900, 700), 0, how) }
  }

  fun stop() {
    runCatching { tone?.stop() }
    runCatching { shake.cancel() }
  }
}

/** At most one call at a time. */
internal object Calls {
  const val DECLINE = "dev.taskmaster.DECLINE"
  const val ANSWER_CALL = "dev.taskmaster.ANSWER_CALL"
  private const val CHANNEL = "tm_calls"
  private var bell: Bell? = null
  private const val PLACE = 7435
  private const val RING_MS = 35_000L
  /** A question older than this is not worth a call. */
  private const val FRESH_MS = 3 * 60_000L

  private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
  @Volatile var now: PhoneCall? = null; private set
  private var ringing: Job? = null

  fun fits(note: JSONObject) = note.optString("call").isNotEmpty() && System.currentTimeMillis() - note.optLong("id") < FRESH_MS

  fun fullScreen(context: Context) = Build.VERSION.SDK_INT < 34 || context.getSystemService(NotificationManager::class.java).canUseFullScreenIntent()

  /** False when the phone is busy: then the note comes as any other. */
  @Synchronized fun ring(context: Context, host: Followed, note: JSONObject): Boolean {
    val audio = context.getSystemService(AudioManager::class.java)
    if (now != null || VoiceService.busy || audio.mode != AudioManager.MODE_NORMAL || !Notices.allowed(context)) return false
    val call = PhoneCall(context.applicationContext, host, note, scope)
    now = call
    channel(context)
    context.getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Taskmaster:Ring").acquire(RING_MS + 5_000)
    manager(context).notify(PLACE, incoming(context, call))
    bell = Bell(context.applicationContext).also { it.ring() }
    ringing = scope.launch {
      delay(RING_MS)
      if (call.view.value.stage == Stage.RINGING) end(context, call, missed = true)
    }
    return true
  }

  /** A call the person asked for, to see how it is. Nothing is decided in it. */
  fun tryNow(context: Context, host: Followed, bot: String, name: String) {
    check(ring(context, host, JSONObject().put("kind", "try").put("bot", bot).put("who", name).put("title", "is trying out a call"))) { "Your phone is busy, or notifications are off." }
    context.startActivity(Intent(context, CallActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
  }

  /** A volume key, as with any call. It goes on ringing without a sound. */
  fun hush() { bell?.stop() }

  /** The call screen says it all, so Android's banner over it goes. Away from that screen it comes back. */
  fun screen(context: Context, seen: Boolean) {
    val call = now ?: return
    if (call.view.value.stage != Stage.RINGING) return
    if (seen) manager(context).cancel(PLACE) else manager(context).notify(PLACE, incoming(context, call))
  }

  /** The question was answered elsewhere while it rang. */
  fun gone(context: Context, host: String, tag: String) {
    val call = now ?: return
    if (call.host.id == host && call.note.optString("tag") == tag && call.view.value.stage == Stage.RINGING) end(context, call, tell = false)
  }

  /** Needs the call screen in front: only then Android lets the microphone go on. */
  fun answer(context: Context) {
    val call = now ?: return
    ringing?.cancel()
    bell?.stop()
    manager(context).cancel(PLACE)
    context.startForegroundService(Intent(context, VoiceService::class.java))
    call.pickUp()
  }

  fun hangUp(context: Context) { now?.let { end(context, it) } }

  fun over(call: PhoneCall) = end(null, call)

  @Synchronized private fun end(context: Context?, call: PhoneCall, missed: Boolean = false, tell: Boolean = true) {
    if (now !== call) return
    now = null
    ringing?.cancel()
    bell?.stop()
    call.close()
    val at = context ?: app ?: return
    manager(at).cancel(PLACE)
    at.stopService(Intent(at, VoiceService::class.java))
    // An open question is still open, so it stays where it can be answered.
    val unheard = missed || !call.pickedUp
    if (tell && !call.settled && call.note.optString("call").isNotEmpty() && (unheard || call.note.optString("kind") == "needs")) Notices.left(at, call.host, call.note, missed)
  }

  @SuppressLint("StaticFieldLeak")
  private var app: Context? = null

  private fun manager(context: Context) = context.getSystemService(NotificationManager::class.java)

  private fun channel(context: Context) {
    app = context.applicationContext
    if (Build.VERSION.SDK_INT < 26) return
    manager(context).createNotificationChannel(NotificationChannel(CHANNEL, "Calls from your bots", NotificationManager.IMPORTANCE_HIGH).apply {
      description = "Rings when a bot needs a decision"
      // `Bell` rings, so the sound does not end with the banner.
      setSound(null, null)
      enableVibration(false)
      lockscreenVisibility = Notification.VISIBILITY_PUBLIC
    })
  }

  private fun screen(context: Context, action: String?) = PendingIntent.getActivity(context, if (action == null) 11 else 12,
    Intent(context, CallActivity::class.java).setAction(action).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)

  fun person(context: Context, call: PhoneCall): Person =
    Person.Builder().setName(call.name).setIcon(Icon.createWithBitmap(Faces.round(context, call.bot, call.name))).setImportant(true).build()

  private fun incoming(context: Context, call: PhoneCall): Notification {
    val decline = PendingIntent.getService(context, 13, Intent(context, NoticeService::class.java).setAction(DECLINE), PendingIntent.FLAG_IMMUTABLE)
    val answer = screen(context, ANSWER_CALL)
    val made = Notices.builder(context, CHANNEL).setCategory(Notification.CATEGORY_CALL).setOngoing(true)
      .setContentTitle(call.name).setContentText(call.note.optString("title")).setFullScreenIntent(screen(context, null), true).setContentIntent(screen(context, null))
    if (Build.VERSION.SDK_INT >= 26) made.setTimeoutAfter(RING_MS + 2_000)
    if (Build.VERSION.SDK_INT >= 31) {
      made.setStyle(Notification.CallStyle.forIncomingCall(person(context, call), decline, answer))
    } else {
      made.addAction(Notification.Action.Builder(null, "Decline", decline).build()).addAction(Notification.Action.Builder(null, "Answer", answer).build())
    }
    return made.build()
  }

  /** The line Android shows while two talk. */
  fun ongoing(context: Context, call: PhoneCall): Notification {
    val end = PendingIntent.getService(context, 14, Intent(context, VoiceService::class.java).setAction(VoiceService.END), PendingIntent.FLAG_IMMUTABLE)
    val made = Notices.builder(context, Notices.FOLLOW).setCategory(Notification.CATEGORY_CALL).setOngoing(true).setContentTitle(call.name).setContentText("On the phone")
      .setContentIntent(screen(context, null)).setUsesChronometer(true).setWhen(System.currentTimeMillis())
    if (Build.VERSION.SDK_INT >= 31) made.setStyle(Notification.CallStyle.forOngoingCall(person(context, call), end))
    else made.addAction(Notification.Action.Builder(null, "Hang up", end).build())
    return made.build()
  }

  fun locked(context: Context) = context.getSystemService(KeyguardManager::class.java).isDeviceLocked
}
