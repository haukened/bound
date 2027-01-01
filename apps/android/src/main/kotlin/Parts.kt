package us.hauken.bound

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.InsetDrawable
import android.graphics.drawable.StateListDrawable
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.text.method.TransformationMethod
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.View.MeasureSpec
import android.view.ViewGroup
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityNodeInfo.RangeInfo
import android.view.inputmethod.EditorInfo
import android.widget.Button
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams
import android.widget.ProgressBar
import android.widget.Switch
import android.widget.TextView
import kotlin.math.max
import kotlin.math.min

// What screens are made of.

const val FILL = ViewGroup.LayoutParams.MATCH_PARENT
const val WRAP = ViewGroup.LayoutParams.WRAP_CONTENT

var View.isThere: Boolean
    get() = visibility == View.VISIBLE
    set(value) { visibility = if (value) View.VISIBLE else View.GONE }

/** What can't be used now is paler. */
fun View.allow(on: Boolean) {
    isEnabled = on
    alpha = if (on) 1f else 0.4f
}

fun View.pad(side: Int, top: Int = side, bottom: Int = top) = setPaddingRelative(context.dp(side), context.dp(top), context.dp(side), context.dp(bottom))

fun Context.text(text: String?, type: Type = Type.TEXT) = TextView(this).apply {
    transformationMethod = Hyphens
    // Bound's words are English everywhere, and would otherwise stay on the left where the rest is on the right.
    textAlignment = View.TEXT_ALIGNMENT_VIEW_START
    style(type)
    show(text)
}

/** Shows a text with an invisible space after each hyphen, because Android only breaks words at spaces. */
object Hyphens : TransformationMethod {
    fun breaking(text: CharSequence): CharSequence = if ('-' in text) text.toString().replace("-", "-\u200b") else text
    override fun getTransformation(source: CharSequence?, view: View?) = breaking(source ?: "")
    override fun onFocusChanged(view: View?, source: CharSequence?, isFocused: Boolean, direction: Int, place: Rect?) {}
}

fun TextView.style(type: Type) {
    setTextSize(TypedValue.COMPLEX_UNIT_SP, type.size)
    typeface = type.font
    setTextColor(context.color(type.tint))
    isAccessibilityHeading = type == Type.TITLE || type == Type.GROUP || type == Type.WARNING_TITLE
}

/** Shows a text, or nothing at all. */
fun TextView.show(text: String?) {
    isThere = !text.isNullOrEmpty()
    // Setting the same again would have TalkBack say it again.
    if (isThere && text != this.text.toString()) this.text = text
}

/** Parts below each other, or side by side, with this much space between those that are shown. */
fun Context.stack(space: Int, vararg parts: View, isLine: Boolean = false) = LinearLayout(this).apply {
    orientation = if (isLine) LinearLayout.HORIZONTAL else LinearLayout.VERTICAL
    spaced(space)
    for (part in parts) addView(part, part.layoutParams ?: LayoutParams(if (isLine) WRAP else FILL, WRAP))
}

fun LinearLayout.spaced(space: Int) {
    if (space == 0) return
    showDividers = LinearLayout.SHOW_DIVIDER_MIDDLE
    dividerDrawable = GradientDrawable().apply { setSize(context.dp(space), context.dp(space)) }
}

fun Context.icon(id: Int, tint: Tint = Tint.TEXT, size: Int = 24) = ImageView(this).apply {
    setImageResource(id)
    imageTintList = ColorStateList.valueOf(context.color(tint))
    layoutParams = LayoutParams(dp(size), dp(size))
    hide()
}

/** A group whose title has a button at the end. The title stays where it would be without, though the button is taller. */
fun Context.group(title: String, end: ImageView, content: View): LinearLayout {
    val name = text(title, Type.GROUP)
    val line = stack(0, name, end, isLine = true).apply {
        gravity = Gravity.CENTER_VERTICAL
        // Also while there's no button.
        minimumHeight = dp(Space.TOUCH)
    }
    (name.layoutParams as LayoutParams).apply { width = 0; weight = 1f }
    // Its icon ends where the card does.
    end.setPaddingRelative(dp(24), 0, 0, 0)
    return stack(0, line, content).apply { layoutParams = LayoutParams(FILL, WRAP).apply { topMargin = -dp(10) } }
}

/** TalkBack doesn't stop at it. */
fun View.hide() { importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS }

/** A group of rows. */
fun Context.card(vararg rows: View) = stack(0, *rows).apply {
    background = outlined(Tint.CARD)
    clipToOutline = true
}

/** A title, and what belongs to it. */
fun Context.group(title: String, content: View) = stack(Space.SMALL, text(title, Type.GROUP), content)

enum class Kind(val text: Tint, val fill: Tint) { MAIN(Tint.WHITE, Tint.COBALT), SOFT(Tint.LINK, Tint.SOFT), REMOVE(Tint.RED, Tint.SOFT), ON_WARNING(Tint.WARNING, Tint.WHITE) }

/** A fully round button. There's one main button on a screen. */
fun Context.button(title: String, kind: Kind = Kind.SOFT, pressed: () -> Unit) = Button(this, null, 0, 0).apply {
    transformationMethod = Hyphens
    text = title
    setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f)
    typeface = Type.STRONG.font
    setTextColor(color(kind.text))
    gravity = Gravity.CENTER
    minimumHeight = dp(Space.BUTTON)
    pad(Space.MEDIUM, 6)
    background = touchable(outlined(kind.fill, 1000), 1000, kind.text)
    isFocusable = true
    setOnClickListener { pressed() }
}

/** A round button with only an icon. */
fun Context.iconButton(id: Int, name: String, tint: Tint = Tint.TEXT, pressed: () -> Unit) = ImageView(this).apply {
    setImageResource(id)
    imageTintList = ColorStateList.valueOf(color(tint))
    scaleType = ImageView.ScaleType.CENTER
    layoutParams = LayoutParams(dp(Space.TOUCH), dp(Space.TOUCH))
    background = touchable(null, 1000)
    contentDescription = name
    tooltipText = name
    isFocusable = true
    accessibilityDelegate = Named(Button::class.java)
    setOnClickListener { pressed() }
}

/** Has TalkBack say that something is a button or a tab. */
class Named(private val kind: Class<*>) : View.AccessibilityDelegate() {
    override fun onInitializeAccessibilityNodeInfo(host: View, info: AccessibilityNodeInfo) {
        super.onInitializeAccessibilityNodeInfo(host, info)
        info.className = kind.name
    }
}

/** Never wider than this, and in the middle of what's wider. */
class Narrow(context: Context, content: View) : FrameLayout(context) {
    init {
        addView(content, LayoutParams(FILL, WRAP))
        layoutParams = LayoutParams(FILL, WRAP, Gravity.CENTER_HORIZONTAL)
    }

    override fun onMeasure(width: Int, height: Int) =
        super.onMeasure(MeasureSpec.makeMeasureSpec(min(MeasureSpec.getSize(width), context.dp(Space.COLUMN)), MeasureSpec.EXACTLY), height)
}

/** Two buttons side by side, or below each other if one of them needs more room. */
class SideBySide(context: Context, vararg parts: View) : LinearLayout(context) {
    init {
        spaced(Space.SMALL)
        for (part in parts) addView(part)
    }

    override fun onMeasure(width: Int, height: Int) {
        val shown = (0 until childCount).map { getChildAt(it) }.filter { it.isThere }
        val room = (MeasureSpec.getSize(width) - paddingStart - paddingEnd - context.dp(Space.SMALL) * (shown.size - 1)) / max(1, shown.size)
        val fits = shown.all { it.measure(0, 0); it.measuredWidth <= room }
        orientation = if (fits) HORIZONTAL else VERTICAL
        for (part in shown) part.layoutParams = if (fits) LayoutParams(0, FILL, 1f) else LayoutParams(FILL, WRAP)
        super.onMeasure(width, height)
    }
}

/** A name, and a value at the end of its line, or below it if there's no room. */
private class Line(context: Context, private val name: View, private val texts: View, private val value: View) : ViewGroup(context) {
    private val gap = context.dp(Space.MEDIUM)
    private val small = context.dp(2)
    private var isBelow = false

    init {
        addView(texts)
        addView(value)
    }

    override fun onMeasure(width: Int, height: Int) {
        val room = MeasureSpec.getSize(width)
        fun upTo(size: Int) = MeasureSpec.makeMeasureSpec(size, MeasureSpec.AT_MOST)
        val any = MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED)
        name.measure(any, any)
        value.measure(any, any)
        val hasValue = value.isThere
        isBelow = hasValue && (name.measuredWidth + gap + value.measuredWidth > room || value.measuredWidth > room / 2)
        value.measure(upTo(room), any)
        texts.measure(MeasureSpec.makeMeasureSpec(if (hasValue && !isBelow) room - gap - value.measuredWidth else room, MeasureSpec.EXACTLY), any)
        setMeasuredDimension(room, if (isBelow) texts.measuredHeight + small + value.measuredHeight else max(texts.measuredHeight, if (hasValue) value.measuredHeight else 0))
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        val isRtl = layoutDirection == LAYOUT_DIRECTION_RTL
        fun put(part: View, atEnd: Boolean, top: Int) {
            val x = if (atEnd != isRtl) width - part.measuredWidth else 0
            part.layout(x, top, x + part.measuredWidth, top + part.measuredHeight)
        }
        put(texts, false, if (isBelow) 0 else (height - texts.measuredHeight) / 2)
        if (value.isThere) put(value, !isBelow, if (isBelow) height - value.measuredHeight else (height - value.measuredHeight) / 2)
    }
}

/**
 * A row in a card: a name, and below it a status if there is one. TalkBack reads all of it at once.
 *
 * @param end goes at the end of the line.
 * @param pressed makes the whole row a button.
 */
open class Row(
    context: Context, title: String, icon: Int? = null, end: View? = null,
    valueType: Type = Type.SECONDARY, titleType: Type = Type.STRONG, pressed: (() -> Unit)? = null,
) : LinearLayout(context) {
    private val title = context.text(title, titleType)
    private val detail = context.text(null, Type.SECONDARY)
    private val value = context.text(null, valueType)

    init {
        gravity = Gravity.CENTER_VERTICAL
        minimumHeight = context.dp(Space.ROW)
        pad(Space.MEDIUM, Space.SMALL)
        spaced(Space.MEDIUM)
        if (icon != null) addView(context.icon(icon))
        addView(Line(context, this.title, context.stack(2, this.title, detail), value), LayoutParams(0, WRAP, 1f))
        if (end != null) addView(end)
        for (place in 0 until childCount) getChildAt(place).hide()
        isScreenReaderFocusable = true
        if (pressed != null) press(pressed)
        show()
    }

    private fun press(pressed: () -> Unit) {
        background = context.touchable(null)
        isFocusable = true
        setOnClickListener { pressed() }
        accessibilityDelegate = Named(Button::class.java)
    }

    /** @param title leave it out if it stays as it is. */
    fun show(detail: String? = null, value: String? = null, title: String? = null) {
        if (title != null) this.title.show(title)
        this.detail.show(detail)
        this.value.show(value)
        val spoken = listOf(this.title.text.toString(), detail, value).filter { !it.isNullOrEmpty() }.joinToString(", ")
        if (contentDescription != spoken) contentDescription = spoken
    }

    companion object {
        /** A row that opens something. */
        fun opening(context: Context, title: String, icon: Int? = null, titleType: Type = Type.STRONG, pressed: () -> Unit) =
            Row(context, title, icon, context.icon(R.drawable.go, Tint.SECONDARY, 16), titleType = titleType, pressed = pressed)
    }
}

/** Has TalkBack say whether a row is on, or chosen. */
private class Checked(private val kind: Class<*>, private val isOn: () -> Boolean) : View.AccessibilityDelegate() {
    override fun onInitializeAccessibilityNodeInfo(host: View, info: AccessibilityNodeInfo) {
        super.onInitializeAccessibilityNodeInfo(host, info)
        info.className = kind.name
        info.isCheckable = true
        @Suppress("DEPRECATION")
        info.isChecked = isOn()
    }
}

/** A row with a switch. It shows what is, and only asks for what the owner wants. */
class SwitchRow private constructor(context: Context, title: String, private val control: Switch, private val wanted: (Boolean) -> Unit) :
    Row(context, title, end = control, pressed = {}) {
    constructor(context: Context, title: String, wanted: (Boolean) -> Unit) : this(context, title, Switch(context), wanted)

    init {
        // Android's own track is too pale to tell on from off.
        control.trackDrawable = StateListDrawable().apply {
            addState(intArrayOf(android.R.attr.state_checked), knob(Tint.COBALT, 52, 32))
            addState(intArrayOf(), knob(Tint.BORDER, 52, 32))
        }
        control.thumbDrawable = InsetDrawable(knob(Tint.WHITE, 24, 24), context.dp(4))
        control.switchMinWidth = context.dp(52)
        // The whole row is the switch.
        control.isClickable = false
        control.isFocusable = false
        setOnClickListener { wanted(!control.isChecked) }
        accessibilityDelegate = Checked(Switch::class.java) { control.isChecked }
    }

    private fun knob(tint: Tint, width: Int, height: Int) = GradientDrawable().apply {
        cornerRadius = context.dp(16f)
        setColor(context.color(tint))
        setSize(context.dp(width), context.dp(height))
    }

    fun show(isOn: Boolean, detail: String? = null, canChange: Boolean = true) {
        show(detail)
        if (control.isChecked != isOn) {
            control.isChecked = isOn
            sendAccessibilityEvent(android.view.accessibility.AccessibilityEvent.TYPE_VIEW_CLICKED)
        }
        allow(canChange)
    }
}

/** One of several rows, of which one can be chosen. */
class ChoiceRow private constructor(context: Context, title: String, icon: Int?, private val mark: ImageView, chosen: () -> Unit) :
    Row(context, title, icon, mark, pressed = chosen) {
    constructor(context: Context, title: String, icon: Int?, chosen: () -> Unit) : this(context, title, icon, context.icon(R.drawable.unchosen), chosen)

    var isChosen = false
        set(value) {
            field = value
            mark.setImageResource(if (value) R.drawable.chosen else R.drawable.unchosen)
            mark.imageTintList = if (value) null else ColorStateList.valueOf(context.color(Tint.SECONDARY))
        }

    init {
        isChosen = false
        accessibilityDelegate = Checked(android.widget.RadioButton::class.java) { isChosen }
    }
}

/**
 * Several texts, each with a line below it, that can be chosen together. Without [chosen], they only say what they are.
 */
class ChoiceCard(context: Context, texts: List<Pair<String, String>>, chosen: (() -> Unit)?) : LinearLayout(context) {
    private val mark = if (chosen != null) context.icon(R.drawable.unchosen, Tint.SECONDARY) else null

    var isChosen = false
        set(value) {
            field = value
            mark?.setImageResource(if (value) R.drawable.chosen else R.drawable.unchosen)
            mark?.imageTintList = if (value) null else ColorStateList.valueOf(context.color(Tint.SECONDARY))
        }

    init {
        gravity = Gravity.CENTER_VERTICAL
        minimumHeight = context.dp(Space.ROW)
        pad(Space.MEDIUM)
        spaced(Space.MEDIUM)
        val all = texts.map { (title, detail) -> context.stack(2, context.text(title, Type.STRONG), context.text(detail, Type.SECONDARY)) }
        addView(context.stack(Space.SMALL, *all.toTypedArray()).apply { hide() }, LayoutParams(0, WRAP, 1f))
        mark?.let(::addView)
        background = if (chosen != null) context.touchable(context.outlined(Tint.CARD)) else context.outlined(Tint.CARD)
        contentDescription = texts.joinToString(", ") { (title, detail) -> "$title, $detail" }
        isScreenReaderFocusable = true
        if (chosen != null) {
            isFocusable = true
            setOnClickListener { chosen() }
            accessibilityDelegate = Checked(android.widget.RadioButton::class.java) { isChosen }
        }
    }
}

enum class Typed { PLAIN, NAME, WORD, WORDS, CODE, ADDRESS }

/** A text field with its label above and any problem below. */
class Field(context: Context, val label: String, entry: Typed, changed: () -> Unit) : LinearLayout(context) {
    private val problem = context.text(null, Type.PROBLEM)
    /** What the engine said last. */
    private var said: String? = null

    val box = object : EditText(context) {
        override fun onInitializeAccessibilityNodeInfo(info: AccessibilityNodeInfo) {
            super.onInitializeAccessibilityNodeInfo(info)
            // Only what's typed would say nothing about what it's for.
            info.hintText = label
            info.isContentInvalid = problem.isThere
            if (problem.isThere) info.error = problem.text
        }
    }

    var text: String
        get() = box.text.toString()
        set(value) { box.setText(value); box.setSelection(box.length()) }

    init {
        orientation = VERTICAL
        spaced(Space.SMALL)
        val name = context.text(label, Type.SECONDARY)
        box.id = View.generateViewId()
        name.labelFor = box.id
        name.hide()
        problem.accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
        box.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f)
        box.setTextColor(context.color(Tint.TEXT))
        box.minimumHeight = context.dp(Space.BUTTON)
        box.pad(Space.MEDIUM, 12)
        box.inputType = InputType.TYPE_CLASS_TEXT or when (entry) {
            Typed.PLAIN -> 0
            Typed.NAME -> InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
            Typed.WORD, Typed.WORDS -> InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
            Typed.CODE -> InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or InputType.TYPE_TEXT_FLAG_CAP_CHARACTERS
            Typed.ADDRESS -> InputType.TYPE_TEXT_VARIATION_URI
        }
        box.typeface = Type.TEXT.font
        box.imeOptions = EditorInfo.IME_ACTION_GO or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        if (entry == Typed.WORDS || entry == Typed.CODE) {
            // Several lines, in which the keyboard's button still goes on.
            box.setHorizontallyScrolling(false)
            box.maxLines = 20
            box.minLines = if (entry == Typed.WORDS) 5 else 4
            box.gravity = Gravity.TOP or Gravity.START
        }
        // Keyboards don't learn from it.
        if (entry == Typed.WORD || entry == Typed.WORDS || entry == Typed.CODE) {
            box.imeOptions = box.imeOptions or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
            box.inputType = box.inputType or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        }
        // Android doesn't write it down to make the window again. The window does that itself, in memory.
        box.isSaveEnabled = false
        box.setOnFocusChangeListener { _, _ -> draw() }
        box.changed {
            say(null)
            changed()
        }
        for (part in listOf(name, box, problem)) addView(part, LayoutParams(FILL, WRAP))
        draw()
    }

    private fun draw() {
        val isMarked = problem.isThere || box.hasFocus()
        box.background = context.shape(null, line = if (problem.isThere) Tint.RED else if (box.hasFocus()) Tint.LINK else Tint.BORDER, width = if (isMarked) 2 else 1)
    }

    /** Says what's wrong, until the text changes. */
    fun say(text: String?) {
        if (text == problem.text.toString() && problem.isThere) return
        problem.show(text)
        draw()
        reveal()
    }

    /** Android only keeps the line in sight that's typed in, and there's little room above a keyboard. */
    fun reveal() {
        problem.post { if (problem.isThere && box.hasFocus()) problem.requestRectangleOnScreen(Rect(0, 0, problem.width, problem.height)) }
    }

    /** The same for what the engine says, which stays there after the text changed. */
    fun hear(text: String?) {
        if (text != said) say(text)
        said = text
    }

    /** Before the engine gets another text. It tells nothing new if that one has the same problem. */
    fun sayAgain() = say(said)
}

fun EditText.changed(act: () -> Unit) = addTextChangedListener(object : TextWatcher {
    override fun beforeTextChanged(text: CharSequence?, start: Int, count: Int, after: Int) {}
    override fun onTextChanged(text: CharSequence?, start: Int, before: Int, count: Int) {}
    override fun afterTextChanged(text: Editable?) = act()
})

/** How much of something is there. */
class Progress(context: Context, private val height: Int = 6) : View(context) {
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private var part = 0f

    fun show(part: Double?) {
        isThere = part != null
        this.part = (part ?: 0.0).toFloat().coerceIn(0f, 1f)
        invalidate()
    }

    override fun onMeasure(width: Int, height: Int) = setMeasuredDimension(MeasureSpec.getSize(width), context.dp(this.height))

    override fun onDraw(canvas: Canvas) {
        val (width, round) = width.toFloat() to height / 2f
        val isThin = context.wantsContrast()
        paint.color = context.color(if (isThin) Tint.BORDER else Tint.SOFT)
        // Both are dark then, so only the part that's done is thick.
        val edge = if (isThin) height / 3f else 0f
        canvas.drawRoundRect(0f, edge, width, height - edge, round, round, paint)
        paint.color = context.color(Tint.COBALT)
        val length = max(height.toFloat(), width * part)
        val start = if (layoutDirection == LAYOUT_DIRECTION_RTL) width - length else 0f
        canvas.drawRoundRect(start, 0f, start + length, height.toFloat(), round, round, paint)
    }

    override fun onInitializeAccessibilityNodeInfo(info: AccessibilityNodeInfo) {
        super.onInitializeAccessibilityNodeInfo(info)
        info.className = ProgressBar::class.java.name
        info.rangeInfo = RangeInfo(RangeInfo.RANGE_TYPE_PERCENT, 0f, 100f, part * 100)
    }
}

/** Shows that something goes on. */
fun Context.ring() = ProgressBar(this).apply {
    indeterminateTintList = ColorStateList.valueOf(color(Tint.LINK))
    hide()
}

/**
 * One part for each of several things. Those that are there already only change, so that TalkBack stays where it is.
 *
 * @param key tells one thing from the others, and from itself once it needs another kind of part.
 * @param make makes the part, and returns it with what shows a change in it.
 */
class Many<T>(val root: LinearLayout, private val key: (T) -> Any, private val make: (T) -> Pair<View, (T) -> Unit>) {
    private class Made<T>(val key: Any, val view: View, val show: (T) -> Unit)

    private val parts = mutableListOf<Made<T>>()

    fun show(things: List<T>) {
        things.forEachIndexed { place, thing ->
            val key = key(thing)
            // Only from here on, so that two of the same get a part each.
            val old = (place until parts.size).firstOrNull { parts[it].key == key }
            if (old != place) {
                val part = if (old == null) make(thing).let { Made(key, it.first, it.second) } else parts.removeAt(old).also { root.removeView(it.view) }
                parts.add(place, part)
                root.addView(part.view, place, LayoutParams(FILL, WRAP))
            }
            parts[place].show(thing)
        }
        while (parts.size > things.size) root.removeView(parts.removeAt(parts.lastIndex).view)
    }
}
