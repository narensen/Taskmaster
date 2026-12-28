package com.taskmaster.localvoice

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.RemoteInput
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyStore
import java.util.concurrent.ConcurrentHashMap
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import org.json.JSONArray
import org.json.JSONObject

/** A computer whose bots this phone listens to. */
internal class Followed(from: JSONObject) {
  val id: String = from.getString("id")
  val name: String = from.optString("name")
  val token: String = from.getString("token")
  val urls = from.optJSONArray("urls").strings()
  private val way = from.optJSONObject("road")
  val road: String? = way?.optString("id")?.ifEmpty { null }
  val relay: String? = way?.takeIf { !it.isNull("relay") }?.optString("relay")?.ifEmpty { null }
  val near = way?.optJSONArray("near").strings()
}

/** Whom to follow, and whether a bot's words on the way are wanted too. */
internal class Wishes(json: String) {
  private val all = JSONObject(json)
  val said = all.optBoolean("said", true)
  /** Off until the person wants it: a bot that needs a decision may ring. */
  val calls = all.optBoolean("calls", false)
  val hosts = all.getJSONArray("hosts").let { a -> (0 until a.length()).map { Followed(a.getJSONObject(it)) } }
}

internal fun JSONArray?.strings(): List<String> = this?.let { a -> (0 until a.length()).map { a.getString(it) } }.orEmpty()

/** What the bots have to say, as Android notifications. */
internal object Notices {
  private const val PREFS = "taskmaster-notices"
  private const val KEY = "taskmaster-notices"
  private const val ASKS = "tm_asks"
  private const val ENDS = "tm_ends"
  private const val SAID = "tm_said"
  const val FOLLOW = "tm_follow"
  private const val NOTE = 7434
  /** News older than this is no news. The feed keeps the last 60 notes. */
  private const val OLD_MS = 12 * 3600_000L
  private const val OLD_WORDS_MS = 30 * 60_000L

  /** The app is in front: the person sees for themselves. */
  @Volatile private var front = false
  /** Questions that came while the app was in front and are still open. */
  private val open = ConcurrentHashMap<String, () -> Unit>()

  private fun prefs(context: Context) = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

  // The tokens open the person's computer, so they lie here only locked with a key that cannot leave this phone.
  private fun key(): SecretKey {
    val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
    (store.getKey(KEY, null) as? SecretKey)?.let { return it }
    return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run {
      init(KeyGenParameterSpec.Builder(KEY, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
        .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build())
      generateKey()
    }
  }

  fun keep(context: Context, wishes: String?) {
    val edit = prefs(context).edit()
    if (wishes == null) {
      edit.clear()
    } else {
      Wishes(wishes)
      val cipher = Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, key()) }
      val locked = cipher.iv + cipher.doFinal(wishes.toByteArray())
      edit.putString("wishes", Base64.encodeToString(locked, Base64.NO_WRAP))
    }
    check(edit.commit()) { "Couldn’t keep this on the phone." }
  }

  /** Nothing when it is off, or when the key is another phone's. */
  fun kept(context: Context): Wishes? = runCatching {
    val locked = Base64.decode(prefs(context).getString("wishes", null) ?: return null, Base64.NO_WRAP)
    val cipher = Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, locked, 0, 12)) }
    Wishes(String(cipher.doFinal(locked, 12, locked.size - 12)))
  }.getOrNull()

  fun after(context: Context, host: String) = prefs(context).getLong("after:$host", 0)
  fun heard(context: Context, host: String, last: Long) = prefs(context).edit().putLong("after:$host", last).apply()

  fun allowed(context: Context) = manager(context).areNotificationsEnabled()
  private fun manager(context: Context) = context.getSystemService(NotificationManager::class.java)

  fun channels(context: Context) {
    if (Build.VERSION.SDK_INT < 26) return
    fun channel(id: String, name: String, about: String, weight: Int) =
      NotificationChannel(id, name, weight).apply { description = about; if (weight <= NotificationManager.IMPORTANCE_LOW) setShowBadge(false) }
    manager(context).createNotificationChannels(listOf(
      channel(ASKS, "A bot needs you", "Questions a bot can’t go on without", NotificationManager.IMPORTANCE_HIGH),
      channel(ENDS, "Work that ended", "Done, or couldn’t finish", NotificationManager.IMPORTANCE_DEFAULT),
      channel(SAID, "On the way", "What a bot tells you while it works", NotificationManager.IMPORTANCE_LOW),
      channel(FOLLOW, "Listening for your bots", "The line Android asks for while the app listens", NotificationManager.IMPORTANCE_MIN),
    ))
  }

  fun builder(context: Context, channel: String): Notification.Builder {
    @Suppress("DEPRECATION")
    val made = if (Build.VERSION.SDK_INT >= 26) Notification.Builder(context, channel) else Notification.Builder(context)
    return made.setSmallIcon(R.drawable.tm_note).setColor(0xFFE4521B.toInt())
  }

  fun whenAway(then: () -> Unit) { if (!front) then() }
  val inFront get() = front

  fun inFront(context: Context, now: Boolean) {
    front = now
    if (now) {
      // What ended or was said is in the chat the person now looks at. An open question stays.
      val manager = manager(context)
      manager.activeNotifications.filter { it.id == NOTE && !it.tag.orEmpty().contains("/ask/") }.forEach { manager.cancel(it.tag, NOTE) }
    } else {
      open.values.forEach { it() }
      open.clear()
    }
  }

  /** What became of a call this note asked for: "rings", "busy", "late", "off". Nothing when it asked for none. */
  fun show(context: Context, host: Followed, note: JSONObject, wishes: Wishes): String? {
    val kind = note.optString("kind")
    val tag = note.optString("tag")
    val manager = manager(context)
    val ask = "${host.id}/ask/$tag"
    val other = "${host.id}/$tag"
    // The question is answered, or its work has ended: either way it is not open any more.
    if (kind != "said") {
      open.remove(ask)
      manager.cancel(ask, NOTE)
      manager.cancel("${host.id}/said-" + tag.removePrefix("bot-"), NOTE)
      Calls.gone(context, host.id, tag)
    }
    val age = System.currentTimeMillis() - note.optLong("id")
    if (kind == "clear" || age > OLD_MS) return null
    if (kind == "said" && (!wishes.said || front || age > OLD_WORDS_MS)) return null
    val needs = kind == "needs"
    val place = if (needs) ask else other
    // A question is already before the person who looks at the app. A call they asked for comes wherever they are.
    val asked = !needs && Calls.fits(note)
    val rings = when {
      kind == "said" || !wishes.calls || note.optString("call").isEmpty() || (front && !asked && Calls.fits(note)) -> null
      !Calls.fits(note) -> "late"
      else -> Calls.ring(context, host, note)
    }
    if (rings == "rings") {
      if (front) runCatching { context.startActivity(Intent(context, CallActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
      return rings
    }
    // The two are talking right now, and the bot says it there.
    if (kind != "said" && Calls.talkingWith?.let { it == note.optString("bot") } == true) return rings
    val several = wishes.hosts.size > 1
    val post = { quiet: Boolean -> manager.notify(place, NOTE, make(context, host, note, place, needs, quiet, several)) }
    when {
      !front || asked -> post(false)
      needs -> open[ask] = { post(true) }
    }
    return rings
  }

  /** What a call left open. */
  fun left(context: Context, host: Followed, note: JSONObject, missed: Boolean) {
    val needs = note.optString("kind") == "needs"
    val place = host.id + (if (needs) "/ask/" else "/") + note.optString("tag")
    val told = if (missed) JSONObject(note.toString()).put("title", "Missed call · " + note.optString("title")) else note
    manager(context).notify(place, NOTE, make(context, host, told, place, needs, !missed, (kept(context)?.hosts?.size ?: 1) > 1))
  }

  private fun make(context: Context, host: Followed, note: JSONObject, place: String, needs: Boolean, quiet: Boolean, several: Boolean): Notification {
    val title = note.optString("title")
    val body = note.optString("body")
    val channel = when { note.optString("kind") == "said" || quiet -> SAID; needs -> ASKS; else -> ENDS }
    val made = builder(context, channel)
      // One line until it is opened: the outcome. Then all of it, with its lists.
      .setContentTitle(title).setContentText(body.substringBefore('\n')).setStyle(Notification.BigTextStyle().bigText(body))
      // Alone in its group. Android would bundle it with the listening line, and a tap on a bundle opens no chat.
      .setGroup(place)
      .setWhen(note.optLong("id")).setShowWhen(true).setAutoCancel(true)
      .setCategory(if (needs) Notification.CATEGORY_MESSAGE else Notification.CATEGORY_STATUS)
      .setPublicVersion(builder(context, channel).setContentTitle(title)
        .setContentText(when { needs -> "Has a question for you"; note.optString("kind") == "failed" -> "Open it to see why"; else -> "Has news for you" }).build())
      .setContentIntent(chat(context, host, note.optString("path"), place))
    val bot = note.optString("bot")
    if (bot.isNotEmpty()) made.setLargeIcon(Faces.round(context, bot, note.optString("who").ifEmpty { title }))
    val about = listOfNotNull(note.optString("about").ifEmpty { null }, host.name.takeIf { several })
    if (about.isNotEmpty()) made.setSubText(about.joinToString(" · "))
    val session = note.optString("session")
    if (needs && session.isNotEmpty()) answers(context, host, note, place).forEach { made.addAction(it) }
    return made.build()
  }

  private fun chat(context: Context, host: Followed, path: String, place: String): PendingIntent? {
    val launch = context.packageManager.getLaunchIntentForPackage(context.packageName) ?: return null
    val at = Uri.parse("https://phone$path")
    val bot = at.getQueryParameter("bot")
    val intent = if (bot.isNullOrEmpty()) launch else Intent(Launches.OPEN).setComponent(launch.component)
      .putExtra("bot", bot).putExtra("session", at.getQueryParameter("turn").orEmpty()).putExtra("host", host.id)
    return PendingIntent.getActivity(context, place.hashCode(), intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
  }

  /** The bot's own choices, or a line to write in. From Android 12 the phone has to be unlocked for it. */
  private fun answers(context: Context, host: Followed, note: JSONObject, place: String): List<Notification.Action> {
    if (Build.VERSION.SDK_INT < 31) return emptyList()
    val choices = note.optJSONArray("options").strings()
    fun intent(turn: Int, text: String?): PendingIntent {
      val to = Intent(context, NoticeService::class.java).setAction(NoticeService.ANSWER)
        .setData(Uri.fromParts("taskmaster", "$place/$turn", null))
        .putExtra("host", host.id).putExtra("session", note.optString("session")).putExtra("question", note.optString("question")).putExtra("place", place)
      if (text != null) to.putExtra("text", text)
      return PendingIntent.getForegroundService(context, turn, to,
        PendingIntent.FLAG_UPDATE_CURRENT or if (text == null) PendingIntent.FLAG_MUTABLE else PendingIntent.FLAG_IMMUTABLE)
    }
    if (choices.isEmpty()) {
      return listOf(Notification.Action.Builder(null, "Answer", intent(0, null))
        .addRemoteInput(RemoteInput.Builder("text").setLabel("Your answer").build()).setAuthenticationRequired(true).build())
    }
    return choices.take(3).mapIndexed { i, text -> Notification.Action.Builder(null, text, intent(i, text)).setAuthenticationRequired(true).build() }
  }

  fun answered(context: Context, place: String) = manager(context).cancel(place, NOTE)

  fun notAnswered(context: Context, host: Followed, session: String, place: String, why: String) {
    val at = place.removePrefix("${host.id}/ask/")
    manager(context).notify(place, NOTE, builder(context, ASKS).setContentTitle(why).setContentText("Open Taskmaster and answer there.")
      .setAutoCancel(true).setContentIntent(chat(context, host, "/", "$at/$session")).build())
  }
}
