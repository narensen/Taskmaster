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
import java.io.IOException
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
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
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull
import okhttp3.Call
import okhttp3.Callback
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import org.json.JSONObject

/**
 * Listens to the paired computers while the app is closed.
 *
 * While a bot works, or the phone charges, one request per computer is held open and a note comes at once. Otherwise
 * the phone asks now and then and lets go of the network. In deep sleep Android runs nothing by itself, so an
 * alarm wakes the listening about every ten minutes.
 */
class NoticeService : Service() {
  internal companion object {
    const val ANSWER = "dev.taskmaster.ANSWER"
    private const val PLACE = 7433
    private const val HOLD_S = 50
    private const val IDLE_MS = 90_000L
    private const val WAKE_MS = 10 * 60_000L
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
      if (on) alarms.setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, SystemClock.elapsedRealtime() + WAKE_MS, poke) else alarms.cancel(poke)
    }
  }

  private class Refused(val code: Int) : IOException("The computer said $code")

  private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
  private var following: Job? = null
  private val nudged = MutableStateFlow(0)
  private val http = OkHttpClient.Builder().connectTimeout(12, TimeUnit.SECONDS).readTimeout(HOLD_S + 25L, TimeUnit.SECONDS).build()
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

  /** Asks again now: the network changed, the alarm rang, or the app went out of sight. */
  fun nudge() {
    awake.acquire(30_000)
    nudged.update { it + 1 }
  }

  override fun onStartCommand(intent: Intent?, flags: Int, id: Int): Int {
    Notices.channels(this)
    val wishes = Notices.kept(this)
    val names = wishes?.hosts?.joinToString(" and ") { it.name }.orEmpty()
    val line = Notices.builder(this, Notices.FOLLOW).setContentTitle("Listening for your bots").setContentText(names).setOngoing(true).setShowWhen(false).setGroup("listening")
    packageManager.getLaunchIntentForPackage(packageName)?.let {
      line.setContentIntent(PendingIntent.getActivity(this, 0, it, PendingIntent.FLAG_IMMUTABLE))
    }
    try {
      startForeground(PLACE, line.build())
    } catch (_: Exception) {
      // Android does not want it from the background just now. The next alarm or opening the app tries again.
      stopSelf()
      return START_NOT_STICKY
    }
    if (wishes == null) {
      stopSelf()
      return START_NOT_STICKY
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
    while (true) {
      val seen = nudged.value
      val rest = try {
        val got = untilNudged(seen) { notes(host, hold = busy || charging()) } ?: continue
        failed = 0
        Notices.heard(this, host.id, got.getLong("last"))
        val list = got.getJSONArray("notes")
        for (i in 0 until list.length()) Notices.show(this, host, list.getJSONObject(i), wishes.said, wishes.hosts.size > 1)
        val was = busy
        busy = got.optBoolean("busy")
        if (busy || was || charging()) 0 else IDLE_MS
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

  private suspend fun notes(host: Followed, hold: Boolean): JSONObject {
    val after = Notices.after(this, host.id)
    return ask(host, "/api/phone/notes?after=$after&wait=${if (hold && after > 0) HOLD_S else 0}", null).also { awake.acquire(10_000) }
  }

  /** The phone's own road first, then the addresses in the network. Only a lost connection moves on to the next. */
  private suspend fun ask(host: Followed, path: String, body: JSONObject?): JSONObject {
    val ways = listOfNotNull(host.road?.let { id -> { "http://127.0.0.1:" + PhoneRoads.of(this).open(id, host.relay, host.near) } }) + host.urls.map { url -> { url } }
    var lost: Exception = IOException("No way to reach this computer")
    for (way in ways) {
      try {
        val request = Request.Builder().url(way() + path).header("Authorization", "Bearer ${host.token}")
        if (body != null) request.post(body.toString().toRequestBody("application/json".toMediaType()))
        return send(request.build())
      } catch (e: CancellationException) {
        throw e
      } catch (e: Refused) {
        throw e
      } catch (e: Exception) {
        lost = e
        // An answer may have arrived although the line broke, so it is never sent twice.
        if (body != null) break
      }
    }
    throw lost
  }

  private suspend fun send(request: Request): JSONObject = suspendCancellableCoroutine { done ->
    val call = http.newCall(request)
    done.invokeOnCancellation { call.cancel() }
    call.enqueue(object : Callback {
      override fun onFailure(call: Call, e: IOException) { if (done.isActive) done.resumeWithException(e) }
      override fun onResponse(call: Call, response: Response) {
        val got = runCatching {
          response.use {
            if (!it.isSuccessful) throw Refused(it.code)
            JSONObject(it.body!!.string())
          }
        }
        if (done.isActive) got.fold(done::resume, done::resumeWithException)
      }
    })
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
        ask(host, "/api/computer/sessions/${android.net.Uri.encode(session)}/resume", JSONObject().put("handoff_id", intent.getStringExtra("question").orEmpty()).put("note", text))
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
