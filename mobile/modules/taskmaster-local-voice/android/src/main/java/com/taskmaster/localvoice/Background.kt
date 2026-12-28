package com.taskmaster.localvoice

import android.app.ActivityManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings

/** What may keep this app from running while nobody looks at it. */
internal object Background {
  /** Android itself lets it run: no battery saving for it, and the person has not restricted it. */
  fun free(context: Context) = context.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(context.packageName) && !limited(context)

  private fun limited(context: Context) = Build.VERSION.SDK_INT >= 28 && context.getSystemService(ActivityManager::class.java).isBackgroundRestricted

  /** Data Saver leaves it its line. */
  fun data(context: Context) = context.getSystemService(ConnectivityManager::class.java).restrictBackgroundStatus != ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED

  // Some makers have a second list of their own, which no app can read. These are the pages where it is.
  private val makers = mapOf(
    "xiaomi" to listOf("com.miui.securitycenter/com.miui.permcenter.autostart.AutoStartManagementActivity"),
    "oppo" to listOf("com.coloros.safecenter/com.coloros.safecenter.startupapp.StartupAppListActivity", "com.coloros.safecenter/com.coloros.safecenter.permission.startup.StartupAppListActivity", "com.oppo.safe/com.oppo.safe.permission.startup.StartupAppListActivity"),
    "vivo" to listOf("com.vivo.permissionmanager/com.vivo.permissionmanager.activity.BgStartUpManagerActivity", "com.iqoo.secure/com.iqoo.secure.ui.phoneoptimize.AddWhiteListActivity"),
    "huawei" to listOf("com.huawei.systemmanager/com.huawei.systemmanager.startupmgr.ui.StartupNormalAppListActivity", "com.huawei.systemmanager/com.huawei.systemmanager.optimize.process.ProtectActivity"),
    "samsung" to listOf("com.samsung.android.lool/com.samsung.android.sm.battery.ui.BatteryActivity"),
  )

  private fun pages(): List<String> {
    val names = listOf(Build.MANUFACTURER, Build.BRAND).map { it.lowercase() }
    val kin = mapOf("redmi" to "xiaomi", "poco" to "xiaomi", "realme" to "oppo", "oneplus" to "oppo", "iqoo" to "vivo", "honor" to "huawei")
    return names.firstNotNullOfOrNull { makers[it] ?: makers[kin[it]] }.orEmpty()
  }

  /** The maker of this phone, when it has such a page. */
  fun maker(context: Context): String? = pages().firstOrNull { open(it).resolveActivity(context.packageManager) != null }?.let { Build.MANUFACTURER.replaceFirstChar(Char::uppercase) }

  private fun open(page: String) = page.split("/").let { (app, screen) -> Intent().setComponent(ComponentName(app, screen)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK) }

  fun ask(context: Context, what: String): Boolean {
    val own = Uri.fromParts("package", context.packageName, null)
    val ways = when (what) {
      "data" -> listOf(Intent(Settings.ACTION_IGNORE_BACKGROUND_DATA_RESTRICTIONS_SETTINGS, own))
      "maker" -> pages().map(::open)
      "limits" -> if (limited(context)) listOf(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, own)) else emptyList()
      else -> emptyList()
    }
    return ways.any { runCatching { context.startActivity(it.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }.isSuccess }
  }
}
