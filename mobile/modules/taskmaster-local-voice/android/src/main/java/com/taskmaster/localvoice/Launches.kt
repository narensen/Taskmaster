package com.taskmaster.localvoice

import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.content.pm.ShortcutInfo
import android.content.pm.ShortcutManager
import android.graphics.drawable.Icon
import android.net.Uri
import android.os.Build
import android.provider.OpenableColumns
import android.util.Base64
import java.io.ByteArrayOutputStream

/** What other apps share to a bot, and the shortcuts under the app's icon. */
object Launches {
  internal const val OPEN = "dev.taskmaster.OPEN"
  private const val MAX_FILES = 4
  private const val MAX_BYTES = 8 * 1024 * 1024

  fun ours(intent: Intent): Boolean =
    intent.action in listOf(Intent.ACTION_SEND, Intent.ACTION_SEND_MULTIPLE, OPEN) &&
      intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY == 0

  fun read(context: Context, intent: Intent): Map<String, Any> {
    if (intent.action == OPEN) {
      return mapOf(
        "kind" to "open",
        "bot" to (intent.getStringExtra("bot") ?: ""),
        "session" to (intent.getStringExtra("session") ?: ""),
        "host" to (intent.getStringExtra("host") ?: ""),
        "talk" to intent.getBooleanExtra("talk", false),
      )
    }
    val subject = intent.getStringExtra(Intent.EXTRA_SUBJECT).orEmpty().trim()
    val words = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString().orEmpty().trim()
    val text = if (subject.isNotEmpty() && !words.contains(subject)) "$subject\n$words".trim() else words
    val all = uris(intent)
    val files = all.take(MAX_FILES).mapNotNull { file(context, it) }
    return mapOf("kind" to "share", "text" to text.take(20000), "files" to files, "skipped" to all.size - files.size)
  }

  @Suppress("DEPRECATION")
  private fun uris(intent: Intent): List<Uri> =
    if (intent.action == Intent.ACTION_SEND_MULTIPLE) {
      intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty().filterNotNull()
    } else {
      listOfNotNull(intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))
    }

  /** Only what another app hands over. A path, or this app's own files, could name something private. */
  private fun file(context: Context, uri: Uri): Map<String, String>? {
    if (uri.scheme != ContentResolver.SCHEME_CONTENT) return null
    if (uri.authority.orEmpty().substringAfter("@").startsWith(context.packageName)) return null
    return try {
      val resolver = context.contentResolver
      var name = resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
        if (it.moveToFirst()) it.getString(0) else null
      } ?: "Shared"
      if (!name.contains('.')) {
        name += "." + (resolver.getType(uri)?.substringAfter('/')?.takeWhile { it.isLetterOrDigit() } ?: "bin")
      }
      val out = ByteArrayOutputStream()
      resolver.openInputStream(uri)?.use { input ->
        val buffer = ByteArray(64 * 1024)
        while (true) {
          val n = input.read(buffer)
          if (n < 0) break
          out.write(buffer, 0, n)
          if (out.size() > MAX_BYTES) return null
        }
      } ?: return null
      mapOf("name" to name.takeLast(120), "data" to Base64.encodeToString(out.toByteArray(), Base64.NO_WRAP))
    } catch (_: Exception) {
      null
    }
  }

  fun shortcuts(context: Context, bots: List<Map<String, String>>) {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N_MR1) return
    val manager = context.getSystemService(ShortcutManager::class.java) ?: return
    val home = context.packageManager.getLaunchIntentForPackage(context.packageName)?.component ?: return
    fun make(id: String, label: String, bot: String, talk: Boolean, rank: Int) =
      ShortcutInfo.Builder(context, id)
        .setShortLabel(label)
        .setRank(rank)
        .setIcon(Icon.createWithResource(context, context.applicationInfo.icon))
        .setIntent(Intent(OPEN).setComponent(home).putExtra("bot", bot).putExtra("talk", talk))
        .build()
    val named = bots.filter { !it["id"].isNullOrBlank() && !it["name"].isNullOrBlank() }.take(3)
    val first = named.firstOrNull() ?: return
    manager.dynamicShortcuts = listOf(make("talk", "Talk", first.getValue("id"), true, 0)) +
      named.mapIndexed { i, b -> make("bot-" + b.getValue("id"), b.getValue("name"), b.getValue("id"), false, i + 1) }
  }
}
