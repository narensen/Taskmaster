package com.taskmaster.localvoice

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import computer.iroh.IrohAndroid
import kotlin.coroutines.resume
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull

/** The [Roads] of this app. One for the process, so a page that starts again finds its doors where they were. */
internal object PhoneRoads {
  private const val SERVICE = "_taskmaster._udp"
  private const val REST_MS = 60_000L
  private var made: Roads? = null
  private var resting: Job? = null
  private val scope = CoroutineScope(Dispatchers.IO)

  @Synchronized fun of(context: Context): Roads = made ?: run {
    val app = context.applicationContext
    val roads = Roads({ IrohAndroid.installAndroidContext(app) }, { id -> nearby(app, id) })
    runCatching {
      app.getSystemService(ConnectivityManager::class.java).registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) = roads.moved()
      })
    }
    roads.also { made = it }
  }

  fun state(id: String) = made?.state(id)

  /** Out of sight and with nothing going on, a phone keeps no connection. A call in progress keeps its own. */
  @Synchronized fun background(ms: Long = REST_MS) {
    val roads = made ?: return
    resting?.cancel()
    resting = scope.launch {
      // Between two sentences nothing is open, and yet the talk goes on.
      do delay(ms) while (Calls.now != null || !roads.rest(ms))
    }
  }

  @Synchronized fun foreground() {
    resting?.cancel()
    resting = null
    made?.moved()
  }

  /** Asks the network around the phone for the computer with this key. Its name there is the key in base32. */
  private suspend fun nearby(context: Context, id: String): List<String> {
    val nsd = context.getSystemService(NsdManager::class.java) ?: return emptyList()
    val name = base32(id)
    var listener: NsdManager.DiscoveryListener? = null
    return try {
      withTimeoutOrNull(6_000) {
        val service = suspendCancellableCoroutine<NsdServiceInfo?> { found ->
          listener = object : NsdManager.DiscoveryListener {
            override fun onServiceFound(info: NsdServiceInfo) {
              if (info.serviceName.equals(name, true) && found.isActive) found.resume(info)
            }
            override fun onStartDiscoveryFailed(type: String, code: Int) { if (found.isActive) found.resume(null) }
            override fun onStopDiscoveryFailed(type: String, code: Int) {}
            override fun onDiscoveryStarted(type: String) {}
            override fun onDiscoveryStopped(type: String) {}
            override fun onServiceLost(info: NsdServiceInfo) {}
          }
          nsd.discoverServices(SERVICE, NsdManager.PROTOCOL_DNS_SD, listener)
        } ?: return@withTimeoutOrNull emptyList()
        suspendCancellableCoroutine { found ->
          @Suppress("DEPRECATION")
          nsd.resolveService(service, object : NsdManager.ResolveListener {
            override fun onResolveFailed(info: NsdServiceInfo, code: Int) { if (found.isActive) found.resume(emptyList()) }
            override fun onServiceResolved(info: NsdServiceInfo) {
              val host = info.host?.hostAddress
              // An address that only means something together with a network card is of no use to the road.
              val at = if (host == null || '%' in host) emptyList() else listOf(if (':' in host) "[$host]:${info.port}" else "$host:${info.port}")
              if (found.isActive) found.resume(at)
            }
          })
        }
      } ?: emptyList()
    } finally {
      listener?.let { runCatching { nsd.stopServiceDiscovery(it) } }
    }
  }

  private fun base32(hex: String): String {
    val out = StringBuilder()
    var bits = 0
    var held = 0
    for (byte in hex.chunked(2)) {
      held = (held shl 8) or byte.toInt(16)
      bits += 8
      while (bits >= 5) {
        bits -= 5
        out.append("abcdefghijklmnopqrstuvwxyz234567"[(held shr bits) and 31])
      }
      held = held and ((1 shl bits) - 1)
    }
    if (bits > 0) out.append("abcdefghijklmnopqrstuvwxyz234567"[(held shl (5 - bits)) and 31])
    return out.toString()
  }
}
