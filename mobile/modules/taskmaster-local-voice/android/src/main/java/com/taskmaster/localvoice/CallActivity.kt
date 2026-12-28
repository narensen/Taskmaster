package com.taskmaster.localvoice

import android.Manifest
import android.animation.ValueAnimator
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.RadialGradient
import android.graphics.RectF
import android.graphics.Shader
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.content.res.ColorStateList
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.ImageButton
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import kotlin.math.cos
import kotlin.math.min
import kotlin.math.sin
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** The screen of a call with a bot, also over the lock screen, and of Talk, which is a call the person starts. The call itself lives in `Calls`, so it goes on without this. */
class CallActivity : Activity() {
  internal companion object {
    private const val MIC = 1
    /** The call screen while someone looks at it. Android opens other apps only from there. */
    @Volatile var front: CallActivity? = null; private set
  }

  private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
  private var call: PhoneCall? = null
  private var watching: Job? = null
  private var wantsAnswer = false
  private var shown: CallView? = null
  private lateinit var orb: Orb
  private lateinit var status: TextView
  private lateinit var about: TextView
  private lateinit var words: TextView
  private lateinit var scroller: ScrollView
  private lateinit var heard: TextView
  private lateinit var choices: LinearLayout
  private lateinit var controls: LinearLayout
  private var mute: ImageButton? = null
  private var loud: ImageButton? = null

  override fun onCreate(state: Bundle?) {
    super.onCreate(state)
    if (Build.VERSION.SDK_INT >= 27) {
      setShowWhenLocked(true)
      setTurnScreenOn(true)
    } else {
      @Suppress("DEPRECATION")
      window.addFlags(WindowManager.LayoutParams.FLAG_SHOW_WHEN_LOCKED or WindowManager.LayoutParams.FLAG_TURN_SCREEN_ON)
    }
    window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    take(intent)
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    take(intent)
  }

  private fun take(intent: Intent) {
    val now = Calls.now ?: return finishAndRemoveTask()
    // Answered in the notification. Once: coming back to this screen later must not answer the next call.
    wantsAnswer = intent.action == Calls.ANSWER_CALL
    intent.action = null
    if (now === call) return
    call = now
    shown = null
    build(now)
    watching?.cancel()
    watching = scope.launch { now.view.collect { draw(now, it) } }
  }

  override fun onResume() {
    super.onResume()
    front = this
    if (wantsAnswer) { wantsAnswer = false; answer() } else Calls.screen(this, seen = true)
  }

  override fun onPause() {
    super.onPause()
    if (front === this) front = null
  }

  override fun onStop() {
    super.onStop()
    Calls.screen(this, seen = false)
  }

  override fun onDestroy() {
    scope.cancel()
    super.onDestroy()
  }

  private fun answer() {
    if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
      requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), MIC)
      return
    }
    try {
      Calls.answer(this)
    } catch (_: Exception) {
      Calls.hangUp(this)
    }
  }

  override fun onRequestPermissionsResult(code: Int, asked: Array<out String>, got: IntArray) {
    super.onRequestPermissionsResult(code, asked, got)
    if (code != MIC) return
    if (got.isNotEmpty() && got[0] == PackageManager.PERMISSION_GRANTED) return answer()
    if (call?.own == true) {
      Toast.makeText(this, "Talk needs the microphone. Allow it for Taskmaster in your phone’s settings.", Toast.LENGTH_LONG).show()
      Calls.giveUp(this)
    } else if (got.isNotEmpty()) about.text = "Taskmaster needs the microphone for a call."
  }

  override fun onKeyDown(code: Int, event: KeyEvent): Boolean {
    if ((code == KeyEvent.KEYCODE_VOLUME_DOWN || code == KeyEvent.KEYCODE_VOLUME_UP) && call?.view?.value?.stage == Stage.RINGING) {
      Calls.hush()
      return true
    }
    return super.onKeyDown(code, event)
  }

  private fun dp(n: Int) = (n * resources.displayMetrics.density).toInt()

  private fun text(size: Float, colour: Int, heavy: Boolean = false) = TextView(this).apply {
    textSize = size
    setTextColor(colour)
    gravity = Gravity.CENTER
    typeface = Typeface.create(if (heavy) "sans-serif-medium" else "sans-serif", Typeface.NORMAL)
  }

  private fun build(call: PhoneCall) {
    val own = Faces.colour(this, call.bot)
    val soft = Faces.mix(own, Color.WHITE, 0.72f)
    val column = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; gravity = Gravity.CENTER_HORIZONTAL; clipToPadding = false; clipChildren = false }
    val root = FrameLayout(this).apply {
      background = GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM, intArrayOf(Faces.mix(own, Color.BLACK, 0.62f), Faces.mix(own, Color.BLACK, 0.80f), Faces.mix(own, Color.BLACK, 0.90f)))
      addView(column, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
    }
    fun full(height: Int = ViewGroup.LayoutParams.WRAP_CONTENT, weight: Float = 0f, top: Int = 0) =
      LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, height, weight).apply { topMargin = dp(top) }

    column.addView(text(34f, Color.WHITE, heavy = true).apply { text = call.name; maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END }, full(top = 28))
    status = text(16f, soft).apply { accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE }
    column.addView(status, full(top = 4))
    orb = Orb(this, call, own)
    column.addView(orb, full(0, 1f, 8))
    about = text(18f, Color.WHITE).apply { maxLines = 3; ellipsize = android.text.TextUtils.TruncateAt.END; setLineSpacing(0f, 1.15f) }
    column.addView(about, full(top = 8))
    heard = text(15f, soft).apply { maxLines = 2; ellipsize = android.text.TextUtils.TruncateAt.END; visibility = View.GONE }
    column.addView(heard, full(top = 8))
    words = text(21f, Color.WHITE, heavy = true).apply { setLineSpacing(0f, 1.18f) }
    scroller = object : ScrollView(this) {
      // Long words scroll in their own place and never push the buttons away.
      override fun onMeasure(w: Int, h: Int) = super.onMeasure(w, View.MeasureSpec.makeMeasureSpec(min(View.MeasureSpec.getSize(h), (resources.displayMetrics.heightPixels * 0.24f).toInt()), View.MeasureSpec.AT_MOST))
    }.apply { isVerticalFadingEdgeEnabled = true; setFadingEdgeLength(dp(18)); addView(words); visibility = View.GONE }
    column.addView(scroller, full(top = 10))
    choices = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
    column.addView(choices, full(top = 12))
    controls = LinearLayout(this).apply { gravity = Gravity.CENTER }
    column.addView(controls, full(top = 22))
    root.setOnApplyWindowInsetsListener { _, insets ->
      val (top, bottom) = if (Build.VERSION.SDK_INT >= 30) insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout()).let { it.top to it.bottom }
        else @Suppress("DEPRECATION") (insets.systemWindowInsetTop to insets.systemWindowInsetBottom)
      column.setPadding(dp(24), top, dp(24), bottom + dp(28))
      insets
    }
    if (Build.VERSION.SDK_INT >= 30) window.setDecorFitsSystemWindows(false)
    else @Suppress("DEPRECATION") { root.systemUiVisibility = View.SYSTEM_UI_FLAG_LAYOUT_STABLE or View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN or View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION }
    @Suppress("DEPRECATION")
    window.statusBarColor = Color.TRANSPARENT
    @Suppress("DEPRECATION")
    window.navigationBarColor = Color.TRANSPARENT
    setContentView(root)
  }

  private fun round(label: String, icon: Int, colour: Int, tint: Int, size: Int, press: () -> Unit): Pair<View, ImageButton> {
    val button = ImageButton(this).apply {
      setImageResource(icon)
      imageTintList = ColorStateList.valueOf(tint)
      scaleType = android.widget.ImageView.ScaleType.CENTER
      background = disc(colour)
      contentDescription = label
      setOnClickListener { performHapticFeedback(android.view.HapticFeedbackConstants.VIRTUAL_KEY); press() }
    }
    val box = LinearLayout(this).apply {
      orientation = LinearLayout.VERTICAL
      gravity = Gravity.CENTER_HORIZONTAL
      addView(button, LinearLayout.LayoutParams(dp(size), dp(size)))
      addView(text(14f, Color.WHITE).apply { text = label; importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO }, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { topMargin = dp(8) })
    }
    return box to button
  }

  private fun disc(colour: Int) = RippleDrawable(ColorStateList.valueOf(0x40FFFFFF), GradientDrawable().apply { shape = GradientDrawable.OVAL; setColor(colour) }, null)

  private fun put(vararg views: View) {
    controls.removeAllViews()
    views.forEach { controls.addView(it, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)) }
  }

  private fun draw(call: PhoneCall, now: CallView) {
    val was = shown
    shown = now
    val before = was?.stage
    if (before == null || (before == Stage.RINGING) != (now.stage == Stage.RINGING)) {
      if (now.stage == Stage.RINGING) {
        put(round("Decline", R.drawable.tm_hang, 0xFFE5484D.toInt(), Color.WHITE, 72) { Calls.hangUp(this) }.first, round("Answer", R.drawable.tm_call, 0xFF2FA866.toInt(), Color.WHITE, 72) { answer() }.first)
        // On a locked phone only what the bot wants is shown, not what it works on.
        val topic = call.note.optString("about")
        about.text = if (topic.isEmpty() || Calls.locked(this)) "" else topic
      } else {
        val (muteBox, muteButton) = round("Mute", R.drawable.tm_mic, 0x33FFFFFF, Color.WHITE, 62) { call.mute() }
        val (loudBox, loudButton) = round("Speaker", R.drawable.tm_speaker, 0x33FFFFFF, Color.WHITE, 62) { call.speaker() }
        mute = muteButton
        loud = loudButton
        put(muteBox, round("End", R.drawable.tm_hang, 0xFFE5484D.toInt(), Color.WHITE, 72) { Calls.hangUp(this) }.first, loudBox)
        about.visibility = View.GONE
        clock(call)
      }
    }
    mark(mute, now.muted, if (now.muted) R.drawable.tm_mic_off else R.drawable.tm_mic)
    mark(loud, now.speaker, R.drawable.tm_speaker)
    status.text = state(call, now)
    if (now.say != was?.say) {
      words.text = now.say
      scroller.scrollTo(0, 0)
      scroller.visibility = if (now.say.isEmpty() || now.stage == Stage.RINGING) View.GONE else View.VISIBLE
    }
    heard.text = if (now.heard.isEmpty()) "" else "You: " + now.heard
    heard.visibility = if (now.heard.isEmpty()) View.GONE else View.VISIBLE
    if (now.options != was?.options) offer(call, now.options)
    val ready = now.stage in listOf(Stage.SPEAKING, Stage.LISTENING, Stage.HEARING)
    for (i in 0 until choices.childCount) choices.getChildAt(i).apply { isEnabled = ready; alpha = if (ready) 1f else 0.45f }
    if (now.stage == Stage.ENDED) scope.launch { delay(650); finishAndRemoveTask() }
  }

  private fun mark(button: ImageButton?, on: Boolean, icon: Int) {
    if (button == null || button.isSelected == on && button.tag == icon) return
    button.isSelected = on
    button.tag = icon
    button.setImageResource(icon)
    button.background = disc(if (on) Color.WHITE else 0x33FFFFFF)
    button.imageTintList = ColorStateList.valueOf(if (on) 0xFF1B1B1B.toInt() else Color.WHITE)
  }

  private fun state(call: PhoneCall, now: CallView): String = if (now.lost && now.stage != Stage.ENDED) "Reconnecting" else when (now.stage) {
    Stage.RINGING -> call.note.optString("title").removePrefix(call.name).trim().ifEmpty { "is calling" }
    Stage.JOINING -> "Connecting"
    Stage.SPEAKING -> "Speaking"
    Stage.LISTENING -> if (now.muted) "You are muted" else "Listening"
    Stage.HEARING -> "Hearing you"
    Stage.THINKING -> "One moment"
    Stage.ENDED -> if (call.own) "Bye" else "Call ended"
  } + if (now.since > 0 && now.stage != Stage.ENDED) " · " + time(now.since) else ""

  private fun time(since: Long) = ((System.currentTimeMillis() - since) / 1000).coerceAtLeast(0).let { "%d:%02d".format(it / 60, it % 60) }

  private fun clock(call: PhoneCall) {
    // A clock that is read aloud every second would drown the bot.
    status.accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_NONE
    scope.launch { while (call.view.value.stage != Stage.ENDED) { status.text = state(call, call.view.value); delay(1000) } }
  }

  private fun offer(call: PhoneCall, options: List<String>) {
    choices.removeAllViews()
    options.take(4).forEach { option ->
      choices.addView(text(16f, Color.WHITE, heavy = true).apply {
        text = option
        maxLines = 2
        ellipsize = android.text.TextUtils.TruncateAt.END
        minHeight = dp(48)
        setPadding(dp(18), dp(10), dp(18), dp(10))
        background = RippleDrawable(ColorStateList.valueOf(0x40FFFFFF), GradientDrawable().apply { cornerRadius = dp(24).toFloat(); setColor(0x26FFFFFF) }, null)
        isClickable = true
        isFocusable = true
        setOnClickListener { call.choose(option) }
      }, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { topMargin = dp(8) })
    }
  }
}

/** The bot in the middle of rings that turn in depth: their far half passes behind it, the near half in front. A tap cuts it off. */
private class Orb(context: Context, private val call: PhoneCall, private val own: Int) : View(context) {
  private class Ring(val wide: Float, val tilt: Float, val lean: Float, val speed: Float, val dots: Int)
  private val rings = listOf(Ring(1.42f, 0.34f, -18f, 0.55f, 3), Ring(1.66f, 0.26f, 24f, -0.4f, 2), Ring(1.9f, 0.42f, 4f, 0.28f, 4))
  private val figure: Bitmap? = Faces.figure(context, call.bot)
  private val letter = call.name.take(1).uppercase()
  private val moves = Build.VERSION.SDK_INT < 26 || ValueAnimator.areAnimatorsEnabled()
  private val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
  private val glow = Paint(Paint.ANTI_ALIAS_FLAG)
  private val ball = Paint(Paint.ANTI_ALIAS_FLAG)
  private val rim = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE }
  private val shade = Paint(Paint.ANTI_ALIAS_FLAG)
  private val light = Faces.mix(own, Color.WHITE, 0.6f)
  private val box = RectF()
  private var level = 0f
  private var spin = 0f
  private var last = 0L

  init {
    contentDescription = "Let ${call.name} stop talking"
    setOnClickListener { call.interrupt() }
  }

  override fun onSizeChanged(w: Int, h: Int, oldW: Int, oldH: Int) {
    val r = radius()
    if (r <= 0) return
    glow.shader = RadialGradient(0f, 0f, r * 2.1f, intArrayOf(Faces.mix(own, Color.WHITE, 0.25f) and 0x00FFFFFF or 0x66000000, own and 0x00FFFFFF), null, Shader.TileMode.CLAMP)
    // Lit from the upper left, as the bots themselves are.
    ball.shader = RadialGradient(-r * 0.38f, -r * 0.5f, r * 1.9f, intArrayOf(Faces.mix(own, Color.WHITE, 0.94f), Faces.mix(own, Color.WHITE, 0.72f), Faces.mix(own, Color.WHITE, 0.34f)), floatArrayOf(0f, 0.5f, 1f), Shader.TileMode.CLAMP)
    rim.shader = LinearGradient(-r, -r, r * 0.4f, r * 0.7f, 0xCCFFFFFF.toInt(), 0x00FFFFFF, Shader.TileMode.CLAMP)
    rim.strokeWidth = r * 0.018f
    shade.shader = RadialGradient(0f, 0f, 1f, Faces.mix(own, Color.BLACK, 0.55f) and 0x00FFFFFF or 0x59000000, own and 0x00FFFFFF, Shader.TileMode.CLAMP)
  }

  private fun radius() = min(width / 4.1f, height / 3.4f)

  /** 60 frames/s × 3 rings of 2 arcs and at most 4 dots, on one screen, and only while it is seen. */
  override fun onDraw(canvas: Canvas) {
    val r = radius()
    if (r <= 0) return
    val now = SystemClock.uptimeMillis()
    val dt = if (last == 0L) 0f else ((now - last) / 1000f).coerceAtMost(0.05f)
    last = now
    val stage = call.view.value.stage
    val to = if (stage == Stage.RINGING) 0.35f + 0.35f * sin(now / 260f) else call.level
    level += (to - level) * (dt * 12).coerceAtMost(1f)
    if (moves) spin += dt * (0.8f + level * 2.4f + if (stage == Stage.THINKING) 1.6f else 0f)
    canvas.save()
    canvas.translate(width / 2f, height / 2f)
    canvas.save()
    canvas.scale(1 + level * 0.22f, 1 + level * 0.22f)
    canvas.drawCircle(0f, 0f, r * 2.1f, glow)
    canvas.restore()
    rings.forEach { half(canvas, it, r, near = false) }
    val bob = if (moves) sin(now / 900f) * r * 0.035f else 0f
    canvas.save()
    canvas.translate(0f, bob)
    canvas.scale(1 + level * 0.06f, 1 + level * 0.06f)
    canvas.drawCircle(0f, 0f, r, ball)
    canvas.drawCircle(0f, 0f, r * 0.99f, rim)
    if (figure != null) {
      val feet = r * 0.6f
      canvas.save()
      canvas.translate(0f, feet)
      canvas.scale(r * 0.5f, r * 0.1f)
      canvas.drawCircle(0f, 0f, 1f, shade)
      canvas.restore()
      // It stands on its feet and stretches with its own voice, and leans in while the person speaks.
      canvas.save()
      val lean = if (!moves) 0f else sin(now / 1300f) * 1.2f + if (stage == Stage.SPEAKING) sin(now / 170f) * level * 2.6f else 0f
      canvas.rotate(lean, 0f, feet)
      if (moves) canvas.scale(1 - level * 0.025f, 1 + level * 0.06f, 0f, feet)
      box.set(-r * 0.86f, -r * 0.9f, r * 0.86f, r * 0.82f)
      paint.style = Paint.Style.FILL
      paint.alpha = 255
      canvas.drawBitmap(figure, null, box, paint)
      canvas.restore()
    } else {
      paint.style = Paint.Style.FILL
      paint.color = Faces.mix(own, Color.BLACK, 0.4f)
      paint.textSize = r * 0.95f
      paint.textAlign = Paint.Align.CENTER
      paint.typeface = Typeface.DEFAULT_BOLD
      canvas.drawText(letter, 0f, -(paint.ascent() + paint.descent()) / 2, paint)
    }
    canvas.restore()
    rings.forEach { half(canvas, it, r, near = true) }
    canvas.restore()
    if (moves && stage != Stage.ENDED) postInvalidateOnAnimation() else if (stage != Stage.ENDED) postInvalidateDelayed(120)
  }

  private fun half(canvas: Canvas, ring: Ring, r: Float, near: Boolean) {
    val a = r * ring.wide * (1 + level * 0.12f)
    val b = a * ring.tilt
    canvas.save()
    // Around its feet, so nothing crosses the face.
    canvas.translate(0f, r * 0.3f)
    canvas.rotate(ring.lean)
    box.set(-a, -b, a, b)
    paint.style = Paint.Style.STROKE
    paint.strokeCap = Paint.Cap.ROUND
    paint.strokeWidth = r * if (near) 0.028f else 0.016f
    paint.color = light
    paint.alpha = ((if (near) 150 else 60) + level * 90).toInt().coerceAtMost(255)
    canvas.drawArc(box, if (near) 0f else 180f, 180f, false, paint)
    paint.style = Paint.Style.FILL
    for (i in 0 until ring.dots) {
      val at = spin * ring.speed * 2 + i * (6.2832f / ring.dots)
      val depth = sin(at)
      if ((depth >= 0) != near) continue
      paint.alpha = (150 + 105 * depth).toInt().coerceIn(50, 255)
      canvas.drawCircle(a * cos(at), b * depth, r * (0.055f + 0.025f * depth) * (1 + level * 0.5f), paint)
    }
    canvas.restore()
  }
}
