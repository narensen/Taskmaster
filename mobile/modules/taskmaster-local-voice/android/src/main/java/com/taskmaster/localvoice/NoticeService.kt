package com.taskmaster.localvoice

import android.app.AlarmManager
import android.app.PendingIntent
import android.app.RemoteInput
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.Network
import android.os.BatteryManager
import android.os.PowerManager
import android.os.SystemClock
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject

/**
 * Listens to the paired computers while the app is closed.
 *
 * While a bot works, the phone charges, or the person was here a moment ago, one request per computer is held open and a
 * note comes at once. Otherwise the phone asks now and then and lets go of the network. In deep sleep Android runs nothing
 * by itself, so an alarm wakes the listening: every three minutes when bots may call and Android lets this app run in the
 * background, else about every ten.
 */
class NoticeService : Service() {
  internal companion object {
    const val ANSWER = "dev.taskmaster.ANSWER"
    private const val PLACE = 7433
    private const val HOLD_S = 50
    private const val IDLE_MS = 90_000L
    private const val WAKE_MS = 10 * 60_000L
    private const val WAKE_FOR_CALLS_MS = 3 * 60_000L
    /** How long the line stays held after the last sign of the person or of work. */
    private const val STIRRED_MS = 15 * 60_000L
    private const val FIRST_RETRY_MS = 5_000L
    private const val LAST_RETRY_MS = 5 * 60_000L
    @Volatile var running: NoticeService? = null

    /** Starts, changes or ends the listening, after what is kept on the phone. */
    fun match(context: Context) {
      if (Notices.kept(context) == null) {
        alarm(context, false)
        context.stopService(Intent(context, NoticeService::class.java))
        return
      }
      alarm(context, true)
      val intent = Intent(context, NoticeService::class.java)
      if (android.os.Build.VERSION.SDK_INT >= 26) context.startForegroundService(intent) else context.startService(intent)
    }

    fun alarm(context: Context, on: Boolean) {
      val alarms = context.getSystemService(AlarmManager::class.java)
      val poke = PendingIntent.getBroadcast(context, 1, Intent(context, NoticeReceiver::class.java), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
      if (!on) return alarms.cancel(poke)
      val free = context.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(context.packageName)
      if (free && Notices.kept(context)?.calls == true) {
        // Android allows this to an app that may run in the background, and holds it back for every other.
        val set = runCatching { alarms.setExactAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, SystemClock.elapsedRealtime() + WAKE_FOR_CALLS_MS, poke) }
        if (set.isSuccess) return
      }
      alarms.setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, SystemClock.elapsedRealtime() + WAKE_MS, poke)
    }
  }

  private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
  private var following: Job? = null
  private val nudged = MutableStateFlow(0)
  @Volatile private var stirredAt = SystemClock.elapsedRealtime()
  private val line = Line(this, HOLD_S + 25L)
  private lateinit var awake: PowerManager.WakeLock
  private val network = object : ConnectivityManager.NetworkCallback() {
    override fun onAvailable(network: Network) = nudge()
  }

  override fun onBind(intent: Intent?) = null

  override fun onCreate() {
    super.onCreate()
    running = this
    awake = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Taskmaster:Notices").apply { setReferenceCounted(false) }
    runCatching { getSystemService(ConnectivityManager::class.java).registerDefaultNetworkCallback(network) }
  }

  override fun onDestroy() {
    running = null
    scope.cancel()
    runCatching { getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(network) }
    if (awake.isHeld) awake.release()
    super.onDestroy()
  }

  /** The person was just here, so a bot may have something for them soon. */
  fun stirred() { stirredAt = SystemClock.elapsedRealtime() }
  private fun lively() = SystemClock.elapsedRealtime() - stirredAt < STIRRED_MS

  /** Asks again now: the network changed, the alarm rang, or the app went out of sight. */
  fun nudge() {
    awake.acquire(30_000)
    nudged.update { it + 1 }
  }

  override fun onStartCommand(intent: Intent?, flags: Int, id: Int): Int {
    Notices.channels(this)
    val wishes = Notices.kept(this)
    val names = wishes?.hosts?.joinToString(" and ") { it.name }.orEmpty()
    val shown = Notices.builder(this, Notices.FOLLOW).setContentTitle("Listening for your bots").setContentText(names).setOngoing(true).setShowWhen(false).setGroup("listening")
    packageManager.getLaunchIntentForPackage(packageName)?.let {
      shown.setContentIntent(PendingIntent.getActivity(this, 0, it, PendingIntent.FLAG_IMMUTABLE))
    }
    try {
      startForeground(PLACE, shown.build())
    } catch (_: Exception) {
      // Android does not want it from the background just now. The next alarm or opening the app tries again.
      stopSelf()
      return START_NOT_STICKY
    }
    if (wishes == null) {
      stopSelf()
      return START_NOT_STICKY
    }
    if (intent?.action == Calls.DECLINE) {
      Calls.hangUp(this)
      if (following?.isActive == true) return START_STICKY
    }
    if (intent?.action == ANSWER) {
      answer(wishes, intent)
      if (following?.isActive == true) return START_STICKY
    }
    following?.cancel()
    following = scope.launch { wishes.hosts.forEach { launch { follow(it, wishes) } } }
    return START_STICKY
  }

  private suspend fun follow(host: Followed, wishes: Wishes) {
    var failed = 0
    var busy = false
    // What this phone did with calls, for the bots that made them. Kept until the computer has it.
    var rang = ""
    while (true) {
      val seen = nudged.value
      val rest = try {
        val hold = busy || charging() || (wishes.calls && lively())
        val telling = rang
        val got = untilNudged(seen) { notes(host, hold, rings = wishes.calls && Notices.allowed(this@NoticeService), rang = telling) } ?: continue
        failed = 0
        rang = ""
        val list = got.getJSONArray("notes").let { all -> (0 until all.length()).map(all::getJSONObject) }
        list.forEachIndexed { i, note ->
          // A question that was settled while the phone slept needs no call and no notification.
          val settled = note.optString("kind") == "needs" && list.drop(i + 1).any { it.optString("tag") == note.optString("tag") && it.optString("kind") != "said" }
          // One note that can't be shown must not take the others with it, nor come back for ever.
          val became = if (settled) null else runCatching { Notices.show(this, host, note, wishes) }.getOrElse { "off" }
          if (became != null) rang += (if (rang.isEmpty()) "" else ",") + note.optLong("id") + ":" + became
        }
        Notices.heard(this, host.id, got.getLong("last"))
        val was = busy
        busy = got.optBoolean("busy")
        if (busy || was) stirred()
        if (busy || was || rang.isNotEmpty() || charging() || (wishes.calls && lively())) 0 else IDLE_MS
      } catch (e: CancellationException) {
        throw e
      } catch (e: Exception) {
        // This phone is not paired there any more. Opening the app says so, too.
        if (e is Refused && e.code == 401) return
        (FIRST_RETRY_MS shl failed.coerceAtMost(6)).coerceAtMost(LAST_RETRY_MS).also { failed++ }
      }
      if (rest == 0L) continue
      // At once, while the phone is still awake: a road left open would wake it all night.
      Notices.whenAway { PhoneRoads.background(2_000) }
      withTimeoutOrNull(rest) { nudged.first { it != seen } }
    }
  }

  /** Nothing when a nudge came first. */
  private suspend fun <T> untilNudged(seen: Int, work: suspend () -> T): T? = coroutineScope {
    val going = async { work() }
    val poke = launch {
      nudged.first { it != seen }
      going.cancel()
    }
    try {
      going.await()
    } catch (e: CancellationException) {
      ensureActive()
      null
    } finally {
      poke.cancel()
    }
  }

  private fun charging() = getSystemService(BatteryManager::class.java).isCharging

  /** The computer is told whether this phone rings, so that a bot does not promise a call that never comes. */
  private suspend fun notes(host: Followed, hold: Boolean, rings: Boolean, rang: String): JSONObject {
    val after = Notices.after(this, host.id)
    // With the processor asleep the line would go dead without anybody noticing, and with it the call.
    if (hold && rings) awake.acquire((HOLD_S + 20) * 1000L)
    val said = if (rang.isEmpty()) "" else "&rang=" + android.net.Uri.encode(rang)
    return line.json(host, "/api/phone/notes?after=$after&wait=${if (hold && after > 0 && rang.isEmpty()) HOLD_S else 0}&calls=${if (rings) "on" else "off"}$said", null).also { awake.acquire(10_000) }
  }

  private fun answer(wishes: Wishes, intent: Intent) {
    val host = wishes.hosts.find { it.id == intent.getStringExtra("host") } ?: return
    val session = intent.getStringExtra("session") ?: return
    val place = intent.getStringExtra("place") ?: return
    val text = (intent.getStringExtra("text") ?: RemoteInput.getResultsFromIntent(intent)?.getCharSequence("text")?.toString())?.trim()
    if (text.isNullOrEmpty()) return
    awake.acquire(30_000)
    scope.launch {
      try {
        // An answer may have arrived although the line broke, so it is never sent twice.
        line.json(host, "/api/computer/sessions/${android.net.Uri.encode(session)}/resume", JSONObject().put("handoff_id", intent.getStringExtra("question").orEmpty()).put("note", text), once = true)
        Notices.answered(this@NoticeService, place)
      } catch (e: CancellationException) {
        throw e
      } catch (e: Exception) {
        Notices.notAnswered(this@NoticeService, host, session, place, if (e is Refused && e.code == 409) "That question was already settled" else "Not sure your answer arrived")
      }
    }
  }
}

/** The alarm, a restart of the phone, and a new version of the app: the listening goes on. */
class NoticeReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    if (Notices.kept(context) == null) return
    val service = NoticeService.running
    if (service != null) {
      service.nudge()
      NoticeService.alarm(context, true)
    } else {
      runCatching { NoticeService.match(context) }
    }
  }
}
