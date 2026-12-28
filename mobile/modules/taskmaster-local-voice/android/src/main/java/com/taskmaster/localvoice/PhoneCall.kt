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
import android.net.wifi.WifiManager
import android.os.Build
import android.os.PowerManager
import android.provider.AlarmClock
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
import kotlinx.coroutines.withContext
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
  /** The line to the computer broke, and it is being asked again. */
  val lost: Boolean = false,
)

/**
 * One call with a bot, until one of the two hangs up. Either the bot rings and the person picks up, or the person opened
 * Talk: then nothing rings, the loudspeaker is on, and the rest is the same.
 */
internal class PhoneCall(private val context: Context, val host: Followed, val note: JSONObject, private val scope: CoroutineScope) {
  private companion object {
    const val PATIENCE_MS = 9_000L
    /** While the bot works both may be quiet for about three minutes. */
    const val WORKING_SILENCES = 20
    /** Someone who opened Talk may think for longer than someone who was called. */
    const val TALK_SILENCES = 5
    val TRIES_MS = longArrayOf(250, 900)
    val TURN_TRIES_MS = longArrayOf(400, 1_500, 3_000, 5_000)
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
  /** The person started it. */
  val own = note.optString("kind") == "talk"
  private val made = System.currentTimeMillis()
  /** The person's turns, counted, so the computer knows one it is asked for again. */
  private var turns = 0L
  /** Why Android's voice spoke last, for the computer's log. */
  @Volatile private var spared = ""
  private val line = Line(context, 60)
  private val mouth = Mouth(PLACES)
  private val spare = SpareVoice(context, PLACES)
  private val said = Channel<Said>(Channel.CONFLATED)
  private val news = Channel<JSONObject>(Channel.UNLIMITED)
  /** What the bot at work said, by its key: once is enough, whichever line brought it. */
  private val told = LinkedHashSet<String>()
  /** The bot is at something the person waits for, so a silence does not end the call. */
  @Volatile private var working = false
  private val state = MutableStateFlow(CallView(stage = if (own) Stage.JOINING else Stage.RINGING))
  val view: StateFlow<CallView> = state
  /** For the picture only: how loud the one who speaks is. */
  @Volatile var level = 0f; private set
  /** The question got its answer in this call. */
  @Volatile var settled = false; private set
  val pickedUp get() = state.value.since > 0
  /** It should have been picked up or given up long ago, or it is over: such a call must not keep the next one from ringing. */
  val stale get() = state.value.stage == Stage.ENDED || (!pickedUp && System.currentTimeMillis() - made > 50_000)
  private var ears: Ears? = null
  private var talk: Job? = null
  private val audio = context.getSystemService(AudioManager::class.java)
  private var focus: AudioFocusRequest? = null
  private var near: PowerManager.WakeLock? = null
  private var radio: WifiManager.WifiLock? = null

  /** Asked for while it rings, so the bot speaks the moment someone picks up. */
  private val opening: Deferred<Pair<JSONObject, ByteArray?>> = scope.async {
    val open = if (note.optString("kind") == "needs") "" else note.optString("body")
    val first = again(TURN_TRIES_MS) { line.json(host, "/api/phone/call", ask().put("start", true).put("open", open)) }
    first to speechPieces(first.optString("say")).firstOrNull()?.let { voice(it) }
  }

  private fun ask() = JSONObject().put("session", session).put("bot", bot)

  /** A phone that goes dark or changes from Wi-Fi to mobile loses a request now and then. The next one mostly gets through. */
  private suspend fun <T> again(waits: LongArray, work: suspend () -> T): T {
    for (wait in waits) {
      try {
        return work().also { state.update { if (it.lost) it.copy(lost = false) else it } }
      } catch (e: CancellationException) {
        throw e
      } catch (e: Exception) {
        // The computer has answered, so asking the same again brings the same.
        if (e is Refused && e.code < 500) throw e
        if (pickedUp && e !is Refused) state.update { it.copy(lost = true) }
        delay(wait)
      }
    }
    return work().also { state.update { it.copy(lost = false) } }
  }

  /** Nothing when the computer has no voice for it, even when asked again. */
  private suspend fun voice(text: String): ByteArray? = try {
    again(TRIES_MS) { line.bytes(host, "/api/computer/voice/speak", JSONObject().put("text", text).put("bot_id", bot)) }
  } catch (e: CancellationException) {
    throw e
  } catch (e: Exception) {
    spared = e.message ?: e.javaClass.simpleName
    null
  }

  fun pickUp() {
    if (pickedUp || talk != null || state.value.stage == Stage.ENDED) return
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
    audio.mode = AudioManager.MODE_IN_COMMUNICATION
    focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
      .setAudioAttributes(AudioAttributes.Builder().setUsage(PLACES).setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build()).build().also { audio.requestAudioFocus(it) }
    val power = context.getSystemService(PowerManager::class.java)
    if (power.isWakeLockLevelSupported(PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK)) {
      near = power.newWakeLock(PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK, "Taskmaster:Near")
    }
    @Suppress("DEPRECATION")
    radio = context.getSystemService(WifiManager::class.java)?.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "Taskmaster:Call")?.apply { setReferenceCounted(false); runCatching { acquire() } }
    // Someone who opened Talk looks at the phone, someone who was called holds it to the ear. A headset is for both.
    speaker(own && !headset())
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
        line.json(host, "/api/phone/call", ask().put("listen", true).put("told", known()))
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
        val most = if (patient) WORKING_SILENCES else if (own) TALK_SILENCES else 2
        if (silent >= most) {
          say(if (patient) "I’ll keep at it and tell you in the chat. Bye." else if (question.isEmpty()) "I’ll let you go. Bye." else "I’ll leave the question in the chat for you. Bye.")
          return
        }
        turn = JSONObject().put("say", if (patient || silent < most - 1) "" else "Are you still there?").put("question", question).put("options", turn.optJSONArray("options")).apply { pending?.let { put("pending", it) } }
        continue
      }
      silent = 0
      state.update { it.copy(stage = Stage.THINKING, heard = if (answer is Said.Words) answer.text else "") }
      val body = ask().put("n", ++turns).put("question", question).put("told", known()).put("clock", true).put("spare", spared)
      spared = ""
      pending?.let { body.put("pending", it) }
      when (answer) {
        is Said.Words -> body.put("text", answer.text)
        is Said.Sound -> body.put("audio_base64", Base64.encodeToString(answer.wav, Base64.NO_WRAP))
        is Said.News, Said.Nothing -> {}
      }
      // The computer knows this turn by its number, so asking twice does nothing twice.
      turn = again(TURN_TRIES_MS) { line.json(host, "/api/phone/call", body) }
      fresh(turn)
      turn.optJSONObject("phone")?.let { if (!clock(it)) turn.put("say", "Android only lets me set that while you look at this call. Open it on the screen and say it again.") }
      state.update { it.copy(heard = turn.optString("heard")) }
    }
  }

  /** An alarm or a timer, in the phone's own clock app. */
  private suspend fun clock(what: JSONObject): Boolean = withContext(Dispatchers.Main) {
    val screen = CallActivity.front ?: return@withContext false
    val set = if (what.optString("kind") == "timer") Intent(AlarmClock.ACTION_SET_TIMER).putExtra(AlarmClock.EXTRA_LENGTH, what.optInt("seconds"))
      else Intent(AlarmClock.ACTION_SET_ALARM).putExtra(AlarmClock.EXTRA_HOUR, what.optInt("hour")).putExtra(AlarmClock.EXTRA_MINUTES, what.optInt("minute"))
    runCatching { screen.startActivity(set.putExtra(AlarmClock.EXTRA_MESSAGE, "Taskmaster").putExtra(AlarmClock.EXTRA_SKIP_UI, true)) }.isSuccess
  }

  /** The bot's own voice from the computer, one piece ahead of the one that plays. False when the person talked over it. */
  private suspend fun say(text: String, first: ByteArray? = null, spareOnly: Boolean = false): Boolean = coroutineScope {
    val pieces = speechPieces(text)
    if (pieces.isEmpty()) return@coroutineScope true
    state.update { it.copy(stage = Stage.SPEAKING, say = text) }
    ears?.guard()
    val watch = launch { while (true) { level = (mouth.loudness * 4).coerceAtMost(1f); delay(33) } }
    fun fetch(i: Int) = async { voice(pieces[i]) }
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

  private fun headset() = audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS).any {
    it.type in listOf(AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_BLUETOOTH_SCO, AudioDeviceInfo.TYPE_BLE_HEADSET)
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
      // Never back to what it was before: that could be a talk which has ended since, and then nothing would ring any more.
      audio.mode = AudioManager.MODE_NORMAL
      audio.abandonAudioFocusRequest(focus!!)
      focus = null
    }
    near?.let { if (it.isHeld) it.release() }
    near = null
    radio?.let { if (it.isHeld) it.release() }
    radio = null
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
  /** A phone that sleeps is woken every few minutes, or every ten where Android does not allow more. Older than that is not worth a call. */
  private const val FRESH_MS = 13 * 60_000L

  private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
  @Volatile var now: PhoneCall? = null; private set
  private var ringing: Job? = null

  fun fits(note: JSONObject) = note.optString("call").isNotEmpty() && System.currentTimeMillis() - note.optLong("id") < FRESH_MS

  fun fullScreen(context: Context) = Build.VERSION.SDK_INT < 34 || context.getSystemService(NotificationManager::class.java).canUseFullScreenIntent()

  /** A call that is over, or that nobody ever picked up, makes room. */
  private fun tidy(context: Context) { now?.takeIf { it.stale }?.let { end(context, it, tell = false) } }

  /** The bot of the talk or call that is on. The computer says its news there. */
  val talkingWith get() = now?.takeIf { it.pickedUp && !it.stale }?.bot

  /** "rings", or why not: then the note comes as any other. Whatever goes wrong here must not stand in the way of the next call. */
  @Synchronized fun ring(context: Context, host: Followed, note: JSONObject): String {
    tidy(context)
    val audio = context.getSystemService(AudioManager::class.java)
    if (!Notices.allowed(context)) return "off"
    if (now != null || VoiceService.busy || audio.mode != AudioManager.MODE_NORMAL) return "busy"
    return try {
      begin(context, host, note)
      "rings"
    } catch (_: Exception) {
      now?.let { runCatching { end(context, it, tell = false) } }
      now = null
      "off"
    }
  }

  /** The person opens Talk. A call that is on already comes to the front instead. */
  @Synchronized fun talk(context: Context, host: Followed, bot: String, name: String) {
    tidy(context)
    val audio = context.getSystemService(AudioManager::class.java)
    if (now == null) {
      check(audio.mode != AudioManager.MODE_IN_CALL && audio.mode != AudioManager.MODE_RINGTONE) { "You’re on another call." }
      check(!VoiceService.busy) { "Your phone is already in a talk." }
      channel(context)
      now = PhoneCall(context.applicationContext, host, JSONObject().put("kind", "talk").put("call", "talk:" + System.currentTimeMillis()).put("bot", bot).put("who", name), scope)
    }
    val answers = now?.let { it.own && !it.pickedUp } == true
    context.startActivity(Intent(context, CallActivity::class.java).setAction(if (answers) ANSWER_CALL else null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
  }

  private fun begin(context: Context, host: Followed, note: JSONObject) {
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
  }

  /** A call the person asked for, to see how it is. Nothing is decided in it. */
  fun tryNow(context: Context, host: Followed, bot: String, name: String) {
    check(ring(context, host, JSONObject().put("kind", "try").put("bot", bot).put("who", name).put("title", "is trying out a call")) == "rings") { "Your phone is busy, or notifications are off." }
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
    NoticeService.running?.stirred()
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

  /** The Android service of a call was not allowed to start, or the microphone was refused. */
  fun giveUp(context: Context) { now?.takeIf { !it.pickedUp && it.own }?.let { end(context, it, tell = false) } }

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
