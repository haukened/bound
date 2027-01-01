package us.hauken.bound

import android.animation.ValueAnimator
import android.app.UiModeManager
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.os.Build
import android.view.accessibility.AccessibilityManager
import kotlin.math.roundToInt

// Bound's look: Android's own text and behavior, with Bound's colors and shapes. The iPhone's Style.swift has the same.

/** Sizes in dp. */
object Space {
    const val TINY = 4
    const val SMALL = 8
    const val MEDIUM = 16
    const val GROUP = 24
    const val EDGE = 24
    const val TOUCH = 48
    const val BUTTON = 52
    const val ROW = 56
    const val BADGE = 96
    const val CORNER = 12
    const val COLUMN = 560
}

fun Context.dp(size: Int) = dp(size.toFloat()).roundToInt()
fun Context.dp(size: Float) = size * resources.displayMetrics.density

enum class Tint(val id: Int) {
    BACKGROUND(R.color.background), CARD(R.color.card), TEXT(R.color.text), SECONDARY(R.color.secondary), LINK(R.color.link),
    SOFT(R.color.soft), RED(R.color.red), COBALT(R.color.cobalt), BORDER(R.color.border), WARNING(R.color.warning),
    WHITE(android.R.color.white),
}

enum class Type(val size: Float, val weight: Int, val tint: Tint) {
    TITLE(28f, 700, Tint.TEXT),
    GROUP(20f, 600, Tint.TEXT),
    STRONG(16f, 600, Tint.TEXT),
    TEXT(16f, 400, Tint.TEXT),
    SUBTITLE(16f, 400, Tint.SECONDARY),
    SECONDARY(14f, 400, Tint.SECONDARY),
    PROBLEM(14f, 400, Tint.RED),
    STRONG_PROBLEM(16f, 600, Tint.RED),
    LINK(14f, 600, Tint.LINK),
    LOG(12f, 400, Tint.TEXT),
    DIGITS(64f, 600, Tint.TEXT),
    WARNING_TITLE(32f, 700, Tint.WHITE),
    WARNING_TEXT(20f, 400, Tint.WHITE);

    val font: Typeface get() = if (this == LOG) Typeface.MONOSPACE else Typeface.create(Typeface.DEFAULT, weight, false)
}

/** Whether the owner asked Android for more contrast. Then nothing is pale, and cards have a line around them. */
fun Context.wantsContrast(): Boolean {
    if (Build.VERSION.SDK_INT >= 36 && getSystemService(AccessibilityManager::class.java).isHighContrastTextEnabled) return true
    return Build.VERSION.SDK_INT >= 34 && getSystemService(UiModeManager::class.java).contrast >= 0.5f
}

fun Context.color(tint: Tint) = getColor(if (tint == Tint.SECONDARY || tint == Tint.BORDER) (if (wantsContrast()) Tint.TEXT else tint).id else tint.id)

/** Whether things may move. The owner can turn that off for all apps. */
fun canMove() = ValueAnimator.areAnimatorsEnabled()

fun Context.shape(fill: Tint?, corner: Int = Space.CORNER, line: Tint? = null, width: Int = 1) = GradientDrawable().apply {
    setColor(fill?.let { color(it) } ?: Color.TRANSPARENT)
    cornerRadius = dp(corner.toFloat())
    if (line != null) setStroke(dp(width), color(line))
}

/** The same with a line around it if the owner wants contrast. */
fun Context.outlined(fill: Tint, corner: Int = Space.CORNER) = shape(fill, corner, Tint.TEXT.takeIf { wantsContrast() })

/** Shows where it's touched. */
fun Context.touchable(below: Drawable?, corner: Int = Space.CORNER, over: Tint = Tint.TEXT) =
    RippleDrawable(ColorStateList.valueOf(color(over) and 0xffffff or 0x22000000), below, shape(Tint.WHITE, corner))
