package com.taskmaster.localvoice

import android.util.Base64
import okhttp3.WebSocket
import org.json.JSONObject
import java.security.*
import java.security.spec.*
import java.nio.ByteBuffer
import javax.crypto.*
import javax.crypto.spec.*
import java.util.Timer
import kotlin.concurrent.schedule

/** Match the browser's uncompressed P-256 keys and directional AES-GCM counters. */
class CloudVoice {
  private val pair = KeyPairGenerator.getInstance("EC").apply { initialize(ECGenParameterSpec("secp256r1")) }.generateKeyPair()
  private fun encode(data: ByteArray) = Base64.encodeToString(data, Base64.NO_WRAP)
  fun offer() = encode(pair.public.encoded.takeLast(65).toByteArray())
  private lateinit var key: SecretKeySpec
  private lateinit var topic: String
  private var sent = 0L
  private var received = 0L
  private var heartbeat: Timer? = null
  fun configure(channel: String, publicKey: String) {
    require(channel.startsWith("realtime:tm-voice-"))
    topic = channel
    val raw = Base64.decode(publicKey, Base64.DEFAULT)
    require(raw.size == 65 && raw[0].toInt() == 4)
    val params = (pair.public as java.security.interfaces.ECPublicKey).params
    val point = ECPoint(java.math.BigInteger(1, raw.copyOfRange(1,33)), java.math.BigInteger(1, raw.copyOfRange(33,65)))
    val peer = KeyFactory.getInstance("EC").generatePublic(ECPublicKeySpec(point, params))
    val agreement = KeyAgreement.getInstance("ECDH")
    agreement.init(pair.private)
    agreement.doPhase(peer, true)
    key = SecretKeySpec(MessageDigest.getInstance("SHA-256").digest(agreement.generateSecret()), "AES")
  }
  private fun crypt(mode: Int, n: Long, bytes: ByteArray): ByteArray {
    val iv = ByteBuffer.allocate(12).putInt(if (mode == Cipher.ENCRYPT_MODE) 0 else 0x01000000).putLong(n).array()
    return Cipher.getInstance("AES/GCM/NoPadding").apply { init(mode, key, GCMParameterSpec(128, iv)) }.doFinal(bytes)
  }
  private fun post(ws: WebSocket, event: String, payload: JSONObject, ref: String, dest: String = topic) =
    ws.send(JSONObject().put("topic",dest).put("event",event).put("payload",payload).put("ref",ref).toString())
  fun join(ws: WebSocket) {
    post(ws,"phx_join",JSONObject("""{"config":{"broadcast":{"self":false,"ack":false},"private":false}}"""),"join")
    heartbeat = Timer(true).apply { schedule(18000L,18000L) { post(ws,"heartbeat",JSONObject(),"beat","phoenix") } }
  }
  // One call × 12.5 packets/sec per direction. No history or unbounded audio queues.
  @Synchronized fun send(ws: WebSocket, data: ByteArray): Boolean {
    val n = ++sent
    val packet = JSONObject().put("n",n).put("data",encode(crypt(Cipher.ENCRYPT_MODE,n,data)))
    return post(ws,"broadcast",JSONObject().put("type","broadcast").put("event","mic").put("payload",packet),n.toString())
  }
  fun receive(ws: WebSocket, text: String): ByteArray? {
    if (text.length > 8192) return null
    val msg = JSONObject(text)
    if (msg.optString("topic") != topic) return null
    val payload = msg.optJSONObject("payload") ?: return null
    if (msg.optString("event") == "phx_reply" && msg.optString("ref") == "join") {
      check(payload.optString("status") == "ok" && send(ws,"start".toByteArray()))
      return null
    }
    if (msg.optString("event") != "broadcast" || payload.optString("event") != "speaker") return null
    val packet = payload.optJSONObject("payload") ?: return null
    val n = packet.optLong("n")
    if (n <= received) return null
    return runCatching { crypt(Cipher.DECRYPT_MODE,n,Base64.decode(packet.getString("data"),Base64.DEFAULT)) }
      .getOrNull()?.also { received = n }
  }
  fun close() { heartbeat?.cancel() }
}
