package us.hauken.bound

import android.content.Context
import android.graphics.Color
import android.graphics.Paint
import android.text.InputFilter
import android.text.InputType
import android.util.TypedValue
import android.view.Gravity
import android.view.accessibility.AccessibilityNodeInfo
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import kotlin.math.max
import kotlin.math.min
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Adding
import us.hauken.bound.engine.AddingStep
import us.hauken.bound.engine.Entry
import us.hauken.bound.engine.Purpose
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.ShownDevice

/** Adding a device or a person, from the code to the result. While a code changes, it's the same screen. */
fun chooseAdding(window: Window, adding: Adding): Pair<Any, () -> Page> = when (val step = adding.step) {
    is AddingStep.Asking -> step to { AskingPage(window, adding, step) }
    is AddingStep.WaitingFor -> step to { WaitingPage(window, adding, step.name) }
    // Making a signature takes no time, so there's nothing else to say for it.
    AddingStep.Connecting, AddingStep.Working -> "connecting" to { ConnectingPage(window) }
    is AddingStep.Added -> "added ${step.name}" to { AddedPage(window, step.name) }
    is AddingStep.Warning -> step to { WarningPage(window, adding, step) }
    is AddingStep.Ended -> step to { EndedPage(window, adding, step) }
    else -> when (adding.entry) {
        Entry.SCAN -> adding.entry to { ScanPage(window, adding) }
        Entry.SHOW_CODE -> adding.entry to { CodePage(window, adding) }
        Entry.SHOW_DIGITS -> adding.entry to { DigitsPage(window, adding) }
        Entry.TYPE -> adding.entry to { TypingPage(window, adding) }
    }
}

private val Adding.isPerson get() = purpose == Purpose.PERSON
private val Adding.title get() = if (isPerson) "Add a person" else "Add a device"
private val Adding.icon get() = if (isPerson) R.drawable.person else R.drawable.devices

/** A screen on the way, which going back leaves. */
abstract class AddingPage(window: Window, title: String = "", subtitle: String? = null) : Page(window, title, subtitle) {
    override val cancel: (() -> Unit) = { window.act(Act.StopAdding) }

    /** Without what Android calls "Nearby devices", there may be no way to the other device. */
    private val nearby = Row(window, "\"${window.nearbyName}\" is off", valueType = Type.LINK) { window.openSettings() }
    protected val nearbyCard = window.card(nearby)

    override fun show(shown: Shown) {
        nearbyCard.isThere = window.cannotFind != null
        nearby.show(window.cannotFind, "Settings")
    }

    protected fun addCancel(title: String = "Cancel") = addButton(title) { cancel() }

    protected fun addChoice(title: String, entry: Entry) = addButton(title) { window.act(Act.ChooseEntry(entry)) }
}

class ScanPage(window: Window, private val adding: Adding) : AddingPage(window, adding.title) {
    override val isSecret = true
    private val finder = Finder(window, if (adding.isPerson) "on their phone" else "on your other device")

    init {
        add(finder)
        addButtons(finder.settings)
        if (adding.isPerson) addChoice("Show my code", Entry.SHOW_CODE)
        addChoice("Enter code", Entry.TYPE)
        addCancel()
    }

    override fun show(shown: Shown) = showTitle(if (finder.look()) adding.title else "Camera is off")

    override fun arrange(width: Int, height: Int) {
        super.arrange(width, height)
        finder.arrange(besideButtons(height))
    }
}

class CodePage(window: Window, adding: Adding) :
    AddingPage(window, adding.title, if (adding.isPerson) "Scan with Bound on their phone" else "Scan with Bound on your other device") {
    override val isSecret = true
    private val code = MovingCode(window)

    init {
        add(nearbyCard, code)
        if (Bound.hasCamera) addChoice(if (adding.isPerson) "Scan their code" else "Scan a code", Entry.SCAN)
        addChoice("Use a code instead", Entry.SHOW_DIGITS)
        addCancel()
    }

    override fun show(shown: Shown) {
        super.show(shown)
        (shown.adding?.step as? AddingStep.Code)?.let { code.show(it.text) }
    }

    override fun arrange(width: Int, height: Int) {
        super.arrange(width, height)
        // On a phone on its side, it's all there below the title.
        code.most = besideButtons(height) - window.dp(100)
    }
}

class DigitsPage(window: Window, adding: Adding) :
    AddingPage(window, "Enter this code", if (adding.isPerson) "On their device, to add a person." else "On your other device.") {
    override val isSecret = true
    private val digits = Fitting(window, Type.DIGITS).apply {
        fontFeatureSettings = "tnum"
        textDirection = android.view.View.TEXT_DIRECTION_LTR
        layoutParams = LinearLayout.LayoutParams(FILL, window.dp(160))
    }

    init {
        add(nearbyCard, digits)
        addChoice("Show a QR code", Entry.SHOW_CODE)
        addChoice("Enter a code", Entry.TYPE)
        addCancel()
    }

    override fun show(shown: Shown) {
        super.show(shown)
        val all = (shown.adding?.step as? AddingStep.Digits)?.digits ?: return
        digits.text = all.chunked(4).joinToString(" ")
        digits.contentDescription = all.toList().joinToString(" ")
    }
}

/** One line in the middle that's never cut, however large text is. */
private class Fitting(context: Context, type: Type) : TextView(context) {
    private val most: Float

    init {
        style(type)
        most = textSize
        gravity = Gravity.CENTER
        // It would rather break than be a hair too wide, and then the second half is gone.
        isSingleLine = true
    }

    override fun onMeasure(width: Int, height: Int) {
        val wide = Paint(paint).apply { textSize = most }.measureText(text.toString())
        setTextSize(TypedValue.COMPLEX_UNIT_PX, if (wide == 0f) most else min(most, most * 0.97f * MeasureSpec.getSize(width) / wide))
        super.onMeasure(width, height)
    }
}

/** Eight boxes, split four and four. Goes on by itself after the last digit. */
class TypingPage(window: Window, adding: Adding) : AddingPage(window, "Enter code", if (adding.isPerson) "From the person you're adding." else null) {
    override val isSecret = true
    private val field = DigitsField(window) { window.act(Act.TypeDigits(it)) }

    init {
        add(field, nearbyCard)
        addChoice("Show a code", Entry.SHOW_CODE)
        addCancel()
    }

    override fun takeKeyboard() {
        field.box.requestFocus()
        openKeyboard(field.box)
    }

    override fun keep() = mapOf("digits" to field.box.text.toString())
    override fun restore(kept: Map<String, Any?>) = field.box.setText(kept["digits"] as String)
}

private class DigitsField(window: Window, done: (String) -> Unit) : FrameLayout(window) {
    private val boxes = List(8) { Fitting(window, Type.TITLE) }

    /** The real field is invisible on top, so that the keyboard, pasting and TalkBack work as usual. */
    val box = object : EditText(window) {
        override fun onInitializeAccessibilityNodeInfo(info: AccessibilityNodeInfo) {
            super.onInitializeAccessibilityNodeInfo(info)
            info.hintText = "Code, 8 digits"
        }
    }

    init {
        // Digits go from left to right everywhere.
        layoutDirection = LAYOUT_DIRECTION_LTR
        val high = max(window.dp(Space.BUTTON), TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 40f, resources.displayMetrics).toInt())
        val line = LinearLayout(window)
        boxes.forEachIndexed { place, digit ->
            line.addView(digit, LinearLayout.LayoutParams(0, high, 1f).apply { marginStart = if (place == 0) 0 else window.dp(if (place == 4) 16 else 4) })
        }
        line.hide()
        addView(line, LayoutParams(FILL, WRAP))
        box.background = null
        box.setPadding(0, 0, 0, 0)
        box.inputType = InputType.TYPE_CLASS_NUMBER
        // On its side, the keyboard would otherwise hide the whole screen.
        // And it learns nothing from a code.
        box.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        box.filters = arrayOf(InputFilter { new, _, _, _, _, _ -> new.filter { it in '0'..'9' } }, InputFilter.LengthFilter(8))
        box.setTextColor(Color.TRANSPARENT)
        box.highlightColor = Color.TRANSPARENT
        box.textCursorDrawable = android.graphics.drawable.ColorDrawable(Color.TRANSPARENT)
        box.setOnFocusChangeListener { _, _ -> draw() }
        box.changed {
            draw()
            if (box.length() == 8) done(box.text.toString())
        }
        addView(box, LayoutParams(FILL, FILL))
        draw()
    }

    private fun draw() = boxes.forEachIndexed { place, digit ->
        val isNext = box.hasFocus() && place == box.length()
        digit.text = box.text.getOrNull(place)?.toString() ?: ""
        digit.background = context.shape(null, line = if (isNext) Tint.LINK else Tint.BORDER, width = if (isNext) 2 else 1)
    }
}

class ConnectingPage(window: Window) : AddingPage(window, "Connecting") {
    init {
        addRing()
        add(nearbyCard)
        addCancel()
    }
}

/** Is this the right one? */
class AskingPage(window: Window, adding: Adding, step: AddingStep.Asking) : Page(window, step.title, step.detail) {
    override val cancel: () -> Unit = { window.act(Act.Answer(false)) }

    init {
        badge(adding.icon)
        addButton(step.yes, Kind.MAIN) { window.act(Act.Answer(true)) }
        addButton("Cancel", pressed = cancel)
    }
}

class WaitingPage(window: Window, adding: Adding, name: String) : AddingPage(window, if (adding.isPerson) "$name has to approve" else "Approve on $name") {
    init {
        badge(adding.icon)
        addCancel()
    }
}

/** Offers to remove the device that a new one took the place of. */
class AddedPage(window: Window, name: String) : Page(window, "$name added", "Did it replace one of these?") {
    private val others = Many<ShownDevice>(window.card(), { it.id.toHexString() }) { device ->
        val row = Row(window, device.name, valueType = Type.PROBLEM) { window.removeDevice(device) }
        row to { row.show(value = "Remove") }
    }

    init {
        add(others.root)
        addButton("Keep all", Kind.MAIN) { window.act(Act.StopAdding) }
    }

    override fun show(shown: Shown) { (shown.adding?.step as? AddingStep.Added)?.let { others.show(it.others) } }
}

/** It didn't work. */
class EndedPage(window: Window, adding: Adding, step: AddingStep.Ended) : AddingPage(window, step.problem.title) {
    init {
        step.problem.detail?.let { add(window.text(it)) }
        if (step.canStartAgain) addButton("Start again", Kind.MAIN) { window.act(Act.ChooseEntry(adding.entry)) }
        addCancel("Close")
    }
}

/** Bound's one kind of loud warning. It fills the screen, and there's no way to go on. */
class WarningPage(window: Window, adding: Adding, step: AddingStep.Warning) : Page(window, step.title, step.detail) {
    override val isLoud = true
    private val again = { window.act(Act.ChooseEntry(adding.entry)) }

    init {
        warn()
        addButton("Start again", Kind.ON_WARNING, again)
    }
}
