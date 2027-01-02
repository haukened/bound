package us.hauken.bound

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.os.SystemClock
import android.view.Gravity
import android.view.View
import android.view.accessibility.AccessibilityNodeInfo
import android.widget.ImageView
import android.widget.LinearLayout
import kotlin.math.cos
import kotlin.math.min
import us.hauken.bound.engine.Dots
import us.hauken.bound.engine.dots

/**
 * The pairing code: a QR code of round dots with a wave running through them. Each new code sweeps in from the top left.
 * The look is in docs/ux.md, and CodeDrawing.swift has the same numbers.
 */
class MovingCode(context: Context) : View(context) {
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private var text: String? = null
    private var now: Dots? = null
    private var before: Dots? = null
    private var since = 0L
    private val moves = canMove()
    /** The height there is for it. */
    var most = Int.MAX_VALUE
        set(value) {
            if (value == field) return
            field = value
            requestLayout()
        }

    init {
        pad(Space.MEDIUM)
        // White in the dark too, because some scanners can't read light on dark.
        background = context.shape(Tint.WHITE)
        contentDescription = "Pairing code, changing every 5 seconds"
        layoutParams = LinearLayout.LayoutParams(context.dp(SIZE), context.dp(SIZE)).apply { gravity = Gravity.CENTER_HORIZONTAL }
    }

    fun show(text: String) {
        if (text == this.text) return
        val next = dots(text) ?: return
        before = now?.takeIf { it.count == next.count && moves }
        this.text = text
        now = next
        since = SystemClock.uptimeMillis()
        invalidate()
    }

    /** Smaller than usual only if there's no room for it, but never too small to scan. */
    override fun onMeasure(width: Int, height: Int) {
        val size = min(MeasureSpec.getSize(width), most.coerceIn(context.dp(LEAST), context.dp(SIZE)))
        setMeasuredDimension(size, size)
    }

    override fun onDraw(canvas: Canvas) {
        val now = now ?: return
        val count = now.count.toInt()
        val unit = (width - 2f * paddingTop) / (count + 2 * QUIET)
        val time = SystemClock.uptimeMillis()
        val sweep = if (moves) (time - since) / 700f else 1f
        canvas.translate(paddingTop.toFloat(), paddingTop.toFloat())
        canvas.scale(unit, unit)
        canvas.translate(QUIET.toFloat(), QUIET.toFloat())
        paint.color = INK
        for (y in 0 until count) for (x in 0 until count) {
            val isOn = now.dark[y * count + x] != 0.toByte()
            val wasOn = before?.let { it.dark[y * count + x] != 0.toByte() } ?: isOn
            if (!isOn && !wasOn) continue
            val diagonal = x + y
            var size = 0.95f
            if (moves) size = 0.7f + 0.125f * (1 - cos((time % 3_270_000 / 1000f - diagonal * 0.0525f) * 1.92146f))
            if (isOn != wasOn) {
                // The edge of the sweep is a tenth of its length wide.
                val changed = ((sweep - 0.9f * diagonal / (2 * count)) * 10).coerceIn(0f, 1f)
                size *= if (isOn) changed else 1 - changed
            }
            if (size > 0) canvas.drawCircle(x + 0.5f, y + 0.5f, size / 2, paint)
        }
        for ((x, y) in listOf(0 to 0, count - 7 to 0, 0 to count - 7)) {
            fun square(inset: Float, round: Float, color: Int) {
                paint.color = color
                canvas.drawRoundRect(x + inset, y + inset, x + 7 - inset, y + 7 - inset, round, round, paint)
            }
            // Rounder outer corners stop some readers from finding the code.
            square(0f, 0.3f, INK)
            square(1f, 1.2f, Color.WHITE)
            square(2f, 0.9f, INK)
        }
        // 30 pictures a second are enough for a slow wave.
        if (moves) postInvalidateDelayed(if (sweep < 1) 0 else 33)
    }

    override fun onInitializeAccessibilityNodeInfo(info: AccessibilityNodeInfo) {
        super.onInitializeAccessibilityNodeInfo(info)
        info.className = ImageView::class.java.name
    }

    private companion object {
        const val SIZE = 320
        const val LEAST = 240
        const val QUIET = 2
        val INK = Color.rgb(0x0A, 0x14, 0x40)
    }
}
