package com.taskmaster.localvoice

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.os.Build
import android.util.Base64
import java.io.ByteArrayInputStream
import java.io.File
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.PublicKey
import java.security.Signature
import java.security.cert.CertificateFactory

/**
 * New versions of this app and of its page, from the person's own computer. The computer is not taken at its
 * word: whatever arrives must carry the signature of the key that signed the app that is running.
 */
object Updates {
  private const val MAX_PAGE = 16 * 1024 * 1024
  private const val MAX_APP = 300L * 1024 * 1024
  private const val DONE = "dev.taskmaster.INSTALLED"

  /** How much of a new version is here while it is being fetched. */
  @Volatile var fetched = 0L; private set

  private fun dir(context: Context) = File(context.filesDir, "update").apply { mkdirs() }
  private fun page(context: Context) = File(dir(context), "page.json")
  private fun app(context: Context) = File(dir(context), "app.apk")

  private val flags = if (Build.VERSION.SDK_INT >= 28) PackageManager.GET_SIGNING_CERTIFICATES else @Suppress("DEPRECATION") PackageManager.GET_SIGNATURES

  private fun own(context: Context): PackageInfo = context.packageManager.getPackageInfo(context.packageName, flags)

  @Suppress("DEPRECATION")
  private fun code(info: PackageInfo) = if (Build.VERSION.SDK_INT >= 28) info.longVersionCode else info.versionCode.toLong()

  @Suppress("DEPRECATION")
  private fun signers(info: PackageInfo): List<ByteArray> =
    ((if (Build.VERSION.SDK_INT >= 28) info.signingInfo?.apkContentsSigners else info.signatures) ?: emptyArray()).map { it.toByteArray() }

  fun build(context: Context): Map<String, Any> {
    val info = own(context)
    val metered = context.getSystemService(ConnectivityManager::class.java)?.isActiveNetworkMetered ?: true
    return mapOf("code" to code(info).toDouble(), "version" to (info.versionName ?: ""), "quiet" to quiet(context), "metered" to metered)
  }

  /** From Android 12 an app may renew itself without a question, once it was the one that installed itself. */
  private fun quiet(context: Context) = Build.VERSION.SDK_INT >= 31 &&
    context.packageManager.canRequestPackageInstalls() &&
    context.packageManager.getInstallSourceInfo(context.packageName).installingPackageName == context.packageName

  fun readPage(context: Context): String? = page(context).takeIf { it.isFile }?.readText()

  fun dropPage(context: Context) { page(context).delete() }

  fun fetchPage(context: Context, base: String, token: String, sign: String): String {
    val bytes = open(base, "/api/phone/app/page", token) { it.readUpTo(MAX_PAGE) }
    check(signed(key(signers(own(context)).first()), bytes, Base64.decode(sign, Base64.DEFAULT))) { "The new screens were not signed by the maker of this app." }
    val part = File(dir(context), "page.part")
    part.writeBytes(bytes)
    check(part.renameTo(page(context))) { "The new screens could not be saved." }
    return String(bytes)
  }

  private fun key(cert: ByteArray): PublicKey = CertificateFactory.getInstance("X.509").generateCertificate(ByteArrayInputStream(cert)).publicKey

  fun signed(key: PublicKey, bytes: ByteArray, sign: ByteArray): Boolean = try {
    Signature.getInstance("SHA256withRSA").run {
      initVerify(key)
      update(bytes)
      verify(sign)
    }
  } catch (_: java.security.GeneralSecurityException) {
    false
  }

  @Synchronized
  fun fetchApp(context: Context, base: String, token: String, size: Long): String {
    waiting(context)?.let { if (app(context).length() == size) return it }
    require(size in 1..MAX_APP) { "The new version has an odd size." }
    check(dir(context).usableSpace > size * 3) { "There is not enough free space for the new version." }
    val part = File(dir(context), "app.part")
    fetched = 0
    try {
      open(base, "/api/phone/app/apk", token) { input ->
        part.outputStream().use { out ->
          val piece = ByteArray(64 * 1024)
          var left = size
          while (true) {
            val n = input.read(piece)
            if (n < 0) break
            left -= n
            check(left >= 0) { "The new version is larger than it said." }
            out.write(piece, 0, n)
            fetched = size - left
          }
          check(left == 0L) { "The download stopped early." }
        }
      }
      check(newer(context, part) != null) { "The new version was not made by the maker of this app." }
      check(part.renameTo(app(context))) { "The new version could not be saved." }
    } finally {
      part.delete()
    }
    return requireNotNull(waiting(context))
  }

  /** The version in `file`, if it is this app, newer, and signed with the same key. Android checks the same again. */
  private fun newer(context: Context, file: File): String? {
    val info = context.packageManager.getPackageArchiveInfo(file.path, flags) ?: return null
    val now = own(context)
    val same = signers(info)
    val fits = info.packageName == context.packageName && code(info) > code(now) && same.isNotEmpty() &&
      same.map { it.toList() }.toSet() == signers(now).map { it.toList() }.toSet()
    return if (fits) info.versionName else null
  }

  /** Gone once it is installed, or when it no longer fits. */
  fun waiting(context: Context): String? {
    val file = app(context).takeIf { it.isFile } ?: return null
    return newer(context, file) ?: run { file.delete(); null }
  }

  fun install(context: Context, quietly: Boolean, problem: (String) -> Unit): Boolean {
    if (waiting(context) == null || (quietly && !quiet(context))) return false
    val file = app(context)
    val installer = context.packageManager.packageInstaller
    val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
      setAppPackageName(context.packageName)
      setSize(file.length())
      if (Build.VERSION.SDK_INT >= 31) setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
    }
    val id = installer.createSession(params)
    try {
      installer.openSession(id).use { session ->
        session.openWrite("app", 0, file.length()).use { out ->
          file.inputStream().use { it.copyTo(out, 64 * 1024) }
          session.fsync(out)
        }
        listen(context, installer, id, quietly, problem)
        val back = Intent(DONE).setPackage(context.packageName)
        val mutable = if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0
        session.commit(PendingIntent.getBroadcast(context, id, back, PendingIntent.FLAG_UPDATE_CURRENT or mutable).intentSender)
      }
    } catch (t: Throwable) {
      runCatching { installer.abandonSession(id) }
      throw t
    }
    return true
  }

  /** Android either asks the person, says what went wrong, or replaces the app, which ends it. */
  private fun listen(context: Context, installer: PackageInstaller, id: Int, quietly: Boolean, problem: (String) -> Unit) {
    val app = context.applicationContext
    val ear = object : BroadcastReceiver() {
      override fun onReceive(c: Context, intent: Intent) {
        if (intent.getIntExtra(PackageInstaller.EXTRA_SESSION_ID, -1) != id) return
        val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
          @Suppress("DEPRECATION")
          val ask = intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT)
          // Nobody is looking, so it waits until the person presses Install.
          if (quietly || ask == null) {
            app.unregisterReceiver(this)
            runCatching { installer.abandonSession(id) }
          } else app.startActivity(ask.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
          return
        }
        app.unregisterReceiver(this)
        if (status == PackageInstaller.STATUS_SUCCESS || quietly) return
        problem(when (status) {
          PackageInstaller.STATUS_FAILURE_ABORTED -> ""
          PackageInstaller.STATUS_FAILURE_STORAGE -> "There is not enough free space for the new version."
          PackageInstaller.STATUS_FAILURE_BLOCKED -> "This phone does not let Taskmaster install apps."
          else -> "Android could not install the new version."
        })
      }
    }
    val filter = IntentFilter(DONE)
    if (Build.VERSION.SDK_INT >= 33) app.registerReceiver(ear, filter, Context.RECEIVER_NOT_EXPORTED)
    else @Suppress("UnspecifiedRegisterReceiverFlag") app.registerReceiver(ear, filter)
  }

  private fun <T> open(base: String, path: String, token: String, read: (InputStream) -> T): T {
    val conn = URL(base.trimEnd('/') + path).openConnection() as HttpURLConnection
    try {
      conn.instanceFollowRedirects = false
      conn.connectTimeout = 15_000
      conn.readTimeout = 60_000
      conn.setRequestProperty("Authorization", "Bearer $token")
      check(conn.responseCode == 200) { "The computer did not send the update (${conn.responseCode})." }
      return conn.inputStream.use(read)
    } finally {
      conn.disconnect()
    }
  }

  private fun InputStream.readUpTo(most: Int): ByteArray {
    val out = java.io.ByteArrayOutputStream()
    val piece = ByteArray(64 * 1024)
    while (true) {
      val n = read(piece)
      if (n < 0) return out.toByteArray()
      out.write(piece, 0, n)
      check(out.size() <= most) { "The new screens are too large." }
    }
  }
}
