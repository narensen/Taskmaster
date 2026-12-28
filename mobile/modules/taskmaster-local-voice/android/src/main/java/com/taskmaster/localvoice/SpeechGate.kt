package com.taskmaster.localvoice

import kotlin.math.floor
import kotlin.math.log10
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sqrt

/**
 * Tells a person's voice from a room, in frames of 20 ms. The same rules and numbers as `web/src/voiceGate.ts`,
 * for sound at 16 kHz.
 *
 * 50 frames/s × 1 open microphone. Each is a sort of 100 numbers and about 30,000 multiplications.
 */
internal class SpeechGate {
  companion object {
    const val RATE = 16000
    const val FRAME = 320
    private const val PITCH_WINDOW = 320
    private const val LAG_MIN = 20
    private const val LAG_MAX = 114
    private const val HP = 0.9586f
  }

  var start = -1L; private set
  var end = -1L; private set
  var samples = 0L; private set
  var level = 0f; private set
  var rms = 0f; private set
  var voiced = false; private set
  val heard get() = start >= 0
  val silenceMs get() = if (heard) (samples - end) * 1000 / RATE else 0

  private var floorDb = -62f
  private var lastIn = 0f
  private var lastOut = 0f
  private val frame = FloatArray(FRAME)
  private val room = ArrayDeque<Float>()
  private val recent = ArrayDeque<Pair<Boolean, Boolean>>()
  private val tail = FloatArray(PITCH_WINDOW + LAG_MAX)

  fun push(pcm: ShortArray) {
    var sum = 0f
    for (i in 0 until FRAME) {
      val x = pcm[i] / 32768f
      lastOut = HP * (lastOut + x - lastIn)
      lastIn = x
      frame[i] = lastOut
      sum += lastOut * lastOut
    }
    samples += FRAME
    rms = sqrt(sum / FRAME)
    val loudness = 20 * log10(rms + 1e-7f)
    room.addLast(loudness)
    if (room.size > 100) room.removeFirst()
    val sorted = room.sorted()
    val quiet = max(-75f, sorted[floor(sorted.size * 0.15f).toInt()])
    floorDb = if (quiet < floorDb) quiet else min(quiet, floorDb + if (heard) 0.12f else 0.5f)
    val loud = loudness > max(-56f, floorDb + 8)
    voiced = pitched() && loudness > max(-56f, floorDb + 4)
    recent.addLast(loud to voiced)
    if (recent.size > 10) recent.removeFirst()
    level = ((loudness - floorDb - 4) / 34).coerceIn(0f, 1f)
    if (!heard) {
      if (recent.count { it.first } >= 5 && recent.count { it.second } >= 4) {
        start = max(0, samples - (recent.size - recent.indexOfFirst { it.first }).toLong() * FRAME)
        end = samples
      }
    } else if ((loud || voiced) && recent.count { it.second } >= 2) {
      end = samples
    }
  }

  /** Whether the last 40 ms repeat themselves the way a voice does. */
  private fun pitched(): Boolean {
    val add = FRAME / 2
    tail.copyInto(tail, 0, add, tail.size)
    for (i in 0 until add) tail[tail.size - add + i] = (frame[i * 2] + frame[i * 2 + 1]) / 2
    var own = 0f
    for (i in 0 until PITCH_WINDOW) own += tail[LAG_MAX + i] * tail[LAG_MAX + i]
    if (own < 1e-9f) return false
    for (lag in LAG_MIN..LAG_MAX) {
      var cross = 0f
      var other = 0f
      for (i in 0 until PITCH_WINDOW) {
        val b = tail[LAG_MAX + i - lag]
        cross += tail[LAG_MAX + i] * b
        other += b * b
      }
      if (cross > 0 && cross * cross > 0.3f * own * other) return true
    }
    return false
  }
}
