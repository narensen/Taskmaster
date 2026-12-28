package com.taskmaster.localvoice

import android.content.Context
import android.content.Intent
import android.provider.CalendarContract
import expo.modules.kotlin.Promise
import expo.modules.kotlin.modules.ModuleDefinitionBuilder

/** What the app does only when it came from the person's own computer. `src/play` has the same function for Google Play. */
internal fun ModuleDefinitionBuilder.ownParts(context: () -> Context, apart: (Promise, () -> Any?) -> Unit, problem: (String) -> Unit) {
  AsyncFunction("appBuild") { Updates.build(context()) }
  AsyncFunction("readPage") { Updates.readPage(context()) }
  AsyncFunction("dropPage") { Updates.dropPage(context()) }
  // Both can take minutes, so they get their own thread and leave the module's queue free.
  AsyncFunction("fetchPage") { base: String, token: String, sign: String, promise: Promise ->
    apart(promise) { Updates.fetchPage(context(), base, token, sign) }
  }
  AsyncFunction("fetchApp") { base: String, token: String, size: Double, promise: Promise ->
    apart(promise) { Updates.fetchApp(context(), base, token, size.toLong()) }
  }
  AsyncFunction("fetchedApp") { Updates.fetched.toDouble() }
  AsyncFunction("waitingApp") { Updates.waiting(context()) }
  AsyncFunction("installApp") { quietly: Boolean, promise: Promise ->
    apart(promise) { Updates.install(context(), quietly, problem) }
  }

  AsyncFunction("askBattery") {
    @Suppress("BatteryLife")
    val ask = Intent(android.provider.Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, android.net.Uri.fromParts("package", context().packageName, null))
    context().startActivity(ask.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
  }

  AsyncFunction("agenda") {
    val now = System.currentTimeMillis()
    val events = mutableListOf<Map<String, Any>>()
    val cols = arrayOf(CalendarContract.Instances.TITLE, CalendarContract.Instances.BEGIN, CalendarContract.Instances.ALL_DAY)
    CalendarContract.Instances.query(context().contentResolver, cols, now, now + 86400000L).use { rows ->
      while (rows != null && events.size < 8 && rows.moveToNext()) {
        events.add(mapOf("title" to (rows.getString(0) ?: "Busy").take(100), "at" to rows.getLong(1).toDouble(), "allDay" to (rows.getInt(2) == 1)))
      }
    }
    events
  }
}
