package com.taskmaster.localvoice

import android.content.Context
import java.io.IOException
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.suspendCancellableCoroutine
import okhttp3.Call
import okhttp3.Callback
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import org.json.JSONObject

internal class Refused(val code: Int) : IOException("The computer said $code")

/** Asks a paired computer without the app being open: the phone's own road first, then the addresses in the network. */
internal class Line(private val context: Context, waitS: Long) {
  private val http = OkHttpClient.Builder().connectTimeout(12, TimeUnit.SECONDS).readTimeout(waitS, TimeUnit.SECONDS).build()

  /** Only a lost connection moves on to the next way. What must not arrive twice is sent `once`. */
  suspend fun bytes(host: Followed, path: String, body: JSONObject?, once: Boolean = false): ByteArray {
    val ways = listOfNotNull(host.road?.let { id -> { "http://127.0.0.1:" + PhoneRoads.of(context).open(id, host.relay, host.near) } }) + host.urls.map { url -> { url } }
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
        if (once) break
      }
    }
    throw lost
  }

  suspend fun json(host: Followed, path: String, body: JSONObject?, once: Boolean = false) = JSONObject(String(bytes(host, path, body, once)))

  private suspend fun send(request: Request): ByteArray = suspendCancellableCoroutine { done ->
    val call = http.newCall(request)
    done.invokeOnCancellation { call.cancel() }
    call.enqueue(object : Callback {
      override fun onFailure(call: Call, e: IOException) { if (done.isActive) done.resumeWithException(e) }
      override fun onResponse(call: Call, response: Response) {
        val got = runCatching {
          response.use {
            if (!it.isSuccessful) throw Refused(it.code)
            it.body!!.bytes()
          }
        }
        if (done.isActive) got.fold(done::resume, done::resumeWithException)
      }
    })
  }
}
