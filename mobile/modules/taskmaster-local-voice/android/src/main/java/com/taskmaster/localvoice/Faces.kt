package com.taskmaster.localvoice

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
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

  /** In a round, light field, for a list. A bot this phone has not seen yet shows its first letter. */
  fun round(context: Context, bot: String, name: String): Bitmap {
    val size = 192
    val out = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
    val canvas = Canvas(out)
    val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
    val own = colour(context, bot)
    val face = figure(context, bot)
    paint.color = if (face == null) own else mix(own, Color.WHITE, 0.78f)
    canvas.drawCircle(size / 2f, size / 2f, size / 2f, paint)
    if (face != null) {
      canvas.drawBitmap(face, null, android.graphics.RectF(size * 0.12f, size * 0.12f, size * 0.88f, size * 0.88f), paint)
    } else {
      paint.color = Color.WHITE
      paint.textSize = size * 0.5f
      paint.typeface = Typeface.DEFAULT_BOLD
      paint.textAlign = Paint.Align.CENTER
      canvas.drawText(name.take(1).uppercase(), size / 2f, size / 2f - (paint.ascent() + paint.descent()) / 2, paint)
    }
    return out
  }

  fun mix(a: Int, b: Int, part: Float): Int {
    fun one(x: Int, y: Int) = (x + (y - x) * part).toInt()
    return Color.rgb(one(Color.red(a), Color.red(b)), one(Color.green(a), Color.green(b)), one(Color.blue(a), Color.blue(b)))
  }
}
