package com.taskmaster.localvoice

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.PorterDuff
import android.graphics.PorterDuffXfermode
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.Shader
import android.graphics.Typeface
import android.util.Base64
import java.io.File

/** The bots' faces as the app shows them, kept so a notification or a call can show them while the app is closed. */
internal object Faces {
  /** Room for a picture of 640 by 640: on the call screen a bot is about that big. */
  private const val MAX = 2_000_000
  private fun dir(context: Context) = File(context.filesDir, "faces").apply { mkdirs() }
  private fun prefs(context: Context) = context.getSharedPreferences("taskmaster-faces", Context.MODE_PRIVATE)
  private fun safe(bot: String) = bot.filter { it.isLetterOrDigit() || it == '-' || it == '_' }.take(80)

  fun keep(context: Context, bot: String, colour: String, picture: String) {
    val name = safe(bot).ifEmpty { return }
    runCatching { Color.parseColor(colour) }.onSuccess { prefs(context).edit().putInt(name, it).apply() }
    val data = picture.substringAfter("base64,", "")
    if (data.isEmpty() || data.length > MAX) return
    val bytes = Base64.decode(data, Base64.DEFAULT)
    if (BitmapFactory.decodeByteArray(bytes, 0, bytes.size) == null) return
    File(dir(context), "$name.png").writeBytes(bytes)
  }

  fun colour(context: Context, bot: String) = prefs(context).getInt(safe(bot), 0xFFFF6B2C.toInt())

  /** The bot itself, on nothing. */
  fun figure(context: Context, bot: String): Bitmap? =
    File(dir(context), safe(bot) + ".png").takeIf { it.isFile }?.let { BitmapFactory.decodeFile(it.path) }
      // A small copy of it, as in a notification, is made in steps, so it stays smooth.
      ?.apply { setHasMipMap(true) }

  /** Head and shoulders in a round field of its own colour, for a list. A bot this phone has not seen yet shows its first letter. */
  fun round(context: Context, bot: String, name: String): Bitmap {
    val size = 256
    val full = size.toFloat()
    val out = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
    val canvas = Canvas(out)
    val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
    val own = colour(context, bot)
    val face = figure(context, bot)
    paint.shader = if (face == null) LinearGradient(0f, 0f, 0f, full, mix(own, Color.WHITE, 0.18f), own, Shader.TileMode.CLAMP)
      else LinearGradient(0f, 0f, 0f, full, mix(own, Color.WHITE, 0.9f), mix(own, Color.WHITE, 0.52f), Shader.TileMode.CLAMP)
    canvas.drawCircle(full / 2, full / 2, full / 2, paint)
    if (face != null) {
      paint.shader = null
      val from = bust(face)
      // Drawn on the round only, so the shoulders end where it does.
      paint.xfermode = PorterDuffXfermode(PorterDuff.Mode.SRC_ATOP)
      canvas.drawBitmap(face, from, RectF(full * 0.1f, full * 0.17f, full * 0.9f, full * 0.97f), paint)
    } else {
      paint.shader = null
      paint.color = Color.WHITE
      paint.textSize = full * 0.5f
      paint.typeface = Typeface.DEFAULT_BOLD
      paint.textAlign = Paint.Align.CENTER
      canvas.drawText(name.take(1).uppercase(), full / 2, full / 2 - (paint.ascent() + paint.descent()) / 2, paint)
    }
    return out
  }

  /** The square from the top of the head down that is as wide as the bot. Looked for in a copy of 64 by 64, once per notification. */
  private fun bust(face: Bitmap): Rect {
    val n = 64
    val small = Bitmap.createScaledBitmap(face, n, n, true)
    val dots = IntArray(n * n).also { small.getPixels(it, 0, n, 0, 0, n, n) }
    val seen = dots.indices.filter { Color.alpha(dots[it]) > 60 }
    if (seen.isEmpty()) return Rect(0, 0, face.width, face.height)
    val left = seen.minOf { it % n }
    val right = seen.maxOf { it % n } + 1
    val top = seen.first() / n
    val bottom = seen.last() / n + 1
    val side = minOf(right - left, bottom - top).coerceAtLeast(n / 4)
    val x = ((left + right - side) / 2).coerceIn(0, n - side)
    val y = top.coerceAtMost(n - side)
    val by = face.width / n.toFloat()
    val down = face.height / n.toFloat()
    return Rect((x * by).toInt(), (y * down).toInt(), ((x + side) * by).toInt(), ((y + side) * down).toInt())
  }

  fun mix(a: Int, b: Int, part: Float): Int {
    fun one(x: Int, y: Int) = (x + (y - x) * part).toInt()
    return Color.rgb(one(Color.red(a), Color.red(b)), one(Color.green(a), Color.green(b)), one(Color.blue(a), Color.blue(b)))
  }
}
