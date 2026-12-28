package com.taskmaster.localvoice

import android.content.Context
import android.content.Intent
import expo.modules.kotlin.Promise
import expo.modules.kotlin.modules.ModuleDefinitionBuilder

/** The build for Google Play: updates come from the store, so nothing here can fetch or install anything. */
@Suppress("UNUSED_PARAMETER")
internal fun ModuleDefinitionBuilder.ownParts(context: () -> Context, apart: (Promise, () -> Any?) -> Unit, problem: (String) -> Unit) {
  // Android's own list, where the person picks the app. Asking outright is kept for a few kinds of app.
  AsyncFunction("askBattery") {
    context().startActivity(Intent(android.provider.Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
  }
}
