package com.taskmaster.localvoice

import computer.iroh.Connection
import computer.iroh.Endpoint
import computer.iroh.EndpointAddr
import computer.iroh.EndpointId
import computer.iroh.EndpointOptions
import computer.iroh.presetN0
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlin.concurrent.thread
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeout

/**
 * This phone's own roads to its computers, on the same Wi-Fi or from far away.
 *
 * Each computer gets a door on this phone, `127.0.0.1:<port>`, open for as long as the app lives. What
 * goes into a door comes out at the computer: one stream of one encrypted connection for each request
 * road. The connection is made when the first request needs it and made again when it broke.
 *
 * Other apps on the phone can reach a door too. The computer treats what comes without a paired
 * device's token as a stranger, so a door alone opens nothing.
 *
 * Nothing here knows Android. [prepare] runs before the first connection, and [look] finds the
 * addresses of a computer on the network the phone is in.
 */
@OptIn(ExperimentalCoroutinesApi::class)
internal class Roads(
  private val prepare: () -> Unit,
  private val look: suspend (id: String) -> List<String>,
) {
  private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO.limitedParallelism(96))
  private val turn = Mutex()
  private var endpoint: Endpoint? = null
  private val roads = ConcurrentHashMap<String, Road>()
  private val open = AtomicInteger()
  @Volatile private var quietSince = System.nanoTime()

  private class Road(val id: String, val door: ServerSocket) {
    @Volatile var relay: String? = null
    @Volatile var near: List<String> = emptyList()
    val turn = Mutex()
    var dialing: Deferred<Connection>? = null
    @Volatile var connection: Connection? = null
    val checking = AtomicBoolean()
  }

  /** The port of the computer's door. Its addresses are taken anew each time. */
  @Synchronized fun open(id: String, relay: String?, near: List<String>): Int {
    val road = roads.getOrPut(id) {
      EndpointId.fromString(id).close()
      Road(id, ServerSocket(0, 64, InetAddress.getByName("127.0.0.1"))).also(::welcome)
    }
    road.relay = relay
    road.near = near
    return road.door.localPort
  }

  /** How the computer is reached now: straight or through a relay, and how long a round trip takes. */
  fun state(id: String): Pair<Boolean, Long>? {
    val connection = roads[id]?.connection ?: return null
    return runCatching {
      if (connection.closeReason() != null) return null
      connection.paths().firstOrNull { it.isSelected }?.let { !it.isRelay to it.rttMs.toLong() }
    }.getOrNull()
  }

  /** The phone moved to another network. The connections move along instead of waiting to time out. */
  fun moved() {
    scope.launch { runCatching { turn.withLock { endpoint }?.networkChange() } }
  }

  /** Lets go of the network when no request has been open for [ms]. The doors stay, and the next request connects again. */
  suspend fun rest(ms: Long): Boolean = turn.withLock {
    val held = endpoint ?: return@withLock true
    if (open.get() > 0 || System.nanoTime() - quietSince < ms * 1_000_000) return@withLock false
    endpoint = null
    roads.values.forEach { it.connection = null }
    runCatching { held.shutdown() }
    runCatching { held.close() }
    true
  }

  private fun welcome(road: Road) {
    thread(name = "tm-road", isDaemon = true) {
      while (true) {
        val socket = try { road.door.accept() } catch (_: Exception) { break }
        open.incrementAndGet()
        scope.launch {
          try { carry(road, socket) } catch (_: Exception) { } finally {
            runCatching { socket.close() }
            quietSince = System.nanoTime()
            open.decrementAndGet()
          }
        }
      }
    }
  }

  private suspend fun carry(road: Road, socket: Socket) {
    socket.tcpNoDelay = true
    var over = connection(road)
    val stream = try {
      over.openBi()
    } catch (_: Exception) {
      // The connection had just broken. One new one, then the request fails like on any other network.
      road.turn.withLock { if (road.connection?.closeReason() != null) road.connection = null }
      over = connection(road)
      over.openBi()
    }
    val send = stream.send()
    val recv = stream.recv()
    // How much is on its way up, and when the last of it left. A photo on a slow line is no sign that the computer has gone.
    val sent = AtomicLong()
    val moved = AtomicLong(System.nanoTime())
    val doubt = scope.launch {
      while (true) {
        val quiet = (System.nanoTime() - moved.get()) / 1_000_000
        // `writeAll` waits while the line is full, so for that long no news is no bad news.
        val patience = if (sent.get() > SMALL) UPLOAD_DOUBT_MS else DOUBT_MS
        if (quiet >= patience) break
        delay(patience - quiet)
      }
      check(road, over, CHECK_MS + (sent.get() / SLOWEST).coerceAtMost(UPLOAD_CHECK_MS))
    }
    try {
      val up = scope.launch {
        val buffer = ByteArray(CHUNK)
        try {
          val from = socket.getInputStream()
          while (true) {
            val n = from.read(buffer)
            if (n < 0) break
            send.writeAll(buffer.copyOf(n))
            sent.addAndGet(n.toLong())
            moved.set(System.nanoTime())
          }
          send.finish()
        } catch (_: Exception) {
          runCatching { send.reset(0uL) }
        }
      }
      try {
        val to = socket.getOutputStream()
        while (true) {
          val bytes = recv.read(CHUNK.toUInt())
          doubt.cancel()
          if (bytes.isEmpty()) break
          to.write(bytes)
        }
      } catch (_: Exception) {
        runCatching { recv.stop(0uL) }
      } finally {
        doubt.cancel()
        // Also ends the reading above.
        runCatching { socket.close() }
        up.join()
      }
    } finally {
      send.close()
      recv.close()
      stream.close()
    }
  }

  /**
   * An answer is slow. The computer may be working on it, or it may have gone away without a word, which
   * the connection itself only notices after half a minute. A computer that is there answers this at once.
   */
  private suspend fun check(road: Road, over: Connection, ms: Long) {
    if (!road.checking.compareAndSet(false, true)) return
    try {
      withTimeout(ms) {
        over.openBi().use { stream ->
          stream.send().use { it.writeAll(HELLO); it.finish() }
          stream.recv().use { check(it.read(16u).isNotEmpty()) }
        }
      }
    } catch (_: Exception) {
      runCatching { over.close(0, ByteArray(0)) }
    } finally {
      road.checking.set(false)
    }
  }

  private suspend fun connection(road: Road): Connection {
    val dialing = road.turn.withLock {
      road.connection?.let { if (it.closeReason() == null) return it }
      road.dialing?.takeIf { it.isActive } ?: scope.async { dial(road).also { road.connection = it } }.also { road.dialing = it }
    }
    return dialing.await()
  }

  /** What is known already and what the network around here answers, at the same time. The first that gets through wins. */
  private suspend fun dial(road: Road): Connection = withTimeout(DIAL_MS) {
    val own = turn.withLock {
      endpoint ?: run {
        prepare()
        Endpoint.bind(EndpointOptions(preset = presetN0())).also { endpoint = it }
      }
    }
    val won = CompletableDeferred<Connection>()
    val left = AtomicInteger(2)
    suspend fun attempt(near: List<String>) {
      EndpointId.fromString(road.id).use { id ->
        EndpointAddr(id, road.relay, near).use { to ->
          val made = own.connect(to, ALPN)
          if (!won.complete(made)) made.close(0, ByteArray(0))
        }
      }
    }
    fun lost(why: Throwable) {
      if (left.decrementAndGet() == 0) won.completeExceptionally(why)
    }
    scope.launch { try { attempt(road.near) } catch (e: Throwable) { lost(e) } }
    val search = scope.launch {
      try {
        val found = look(road.id).filter { it !in road.near }
        check(found.isNotEmpty()) { "not on this network" }
        attempt(found)
      } catch (e: Throwable) { lost(e) }
    }
    won.await().also { search.cancel() }
  }

  private companion object {
    val ALPN = "taskmaster/phone/1".toByteArray()
    const val CHUNK = 64 * 1024
    const val DIAL_MS = 20_000L
    const val DOUBT_MS = 1_000L
    const val CHECK_MS = 2_500L
    /** Above this it is a file or a sentence, not a question. */
    const val SMALL = 48 * 1024L
    const val UPLOAD_DOUBT_MS = 8_000L
    const val UPLOAD_CHECK_MS = 30_000L
    /** Bytes in a millisecond on a poor mobile line. */
    const val SLOWEST = 40L
    val HELLO = "GET /api/health HTTP/1.1\r\nHost: taskmaster\r\nConnection: close\r\n\r\n".toByteArray()
  }
}
