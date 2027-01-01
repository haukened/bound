package us.hauken.bound

import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams
import android.widget.ScrollView
import us.hauken.bound.engine.Shown

/** One screen: a title, one column of content, and its buttons. The main button comes first. */
abstract class Page(protected val window: Window, title: String = "", subtitle: String? = null) {
    private val title = window.text(title, Type.TITLE)
    private val subtitle = window.text(subtitle, Type.SUBTITLE)
    private val titles = window.stack(Space.TINY, this.title, this.subtitle)
    private val column = window.stack(Space.GROUP, titles)
    private val buttons = window.stack(Space.SMALL)
    private val inOrder = mutableListOf<View>()
    private val footer = Narrow(window, buttons)
    private val scroller = ScrollView(window)
    private val fields = mutableListOf<Field>()
    private var main: Button? = null

    val root = window.stack(0)

    /** What going back does here, unless it goes to the screen before. */
    open val cancel: (() -> Unit)? = null

    /** Whether it has recovery words, which stay out of pictures of the screen. */
    open val isSecret = false

    /** Whether it fills the screen, without tabs or a way back. */
    open val isLoud = false

    init {
        column.pad(Space.EDGE, Space.SMALL, Space.MEDIUM)
        scroller.isFillViewport = true
        scroller.defaultFocusHighlightEnabled = false
        scroller.setOnScrollChangeListener { _, _, y, _, _ -> if (y + 2 * scroller.height > scroller.getChildAt(0).height) nearsEnd() }
        scroller.addView(FrameLayout(window).apply { addView(Narrow(window, column)) }, FrameLayout.LayoutParams(FILL, WRAP))
        buttons.pad(Space.EDGE, Space.SMALL, Space.MEDIUM)
        root.addView(scroller, LayoutParams(FILL, 0, 1f))
        root.addView(footer, LayoutParams(FILL, WRAP).apply { gravity = android.view.Gravity.CENTER_HORIZONTAL })
        // A touch beside what it has mustn't reach another screen below it.
        root.isClickable = false
        root.setBackgroundColor(window.color(Tint.BACKGROUND))
        showTitle(title, subtitle)
    }

    /** Shows how things are now. */
    open fun show(shown: Shown) {}

    /** There's less than a screen left below. */
    open fun nearsEnd() {}

    /** Another screen takes its place. */
    open fun left() {}

    /** What the owner typed or chose, for the same screen made again. It never leaves the memory. */
    open fun keep(): Map<String, Any?> = fields.associate { it.label to it.text }
    open fun restore(kept: Map<String, Any?>) = fields.forEach { field -> (kept[field.label] as? String)?.let { field.text = it } }

    protected fun showTitle(title: String, subtitle: String? = null) {
        this.title.show(title)
        this.subtitle.show(subtitle)
        titles.isThere = title != ""
        // TalkBack says it once this screen is there.
        val spoken = listOfNotNull(title, subtitle).joinToString(", ")
        if (root.accessibilityPaneTitle != spoken) root.accessibilityPaneTitle = spoken
    }

    protected fun warn() {
        root.setBackgroundColor(window.color(Tint.WARNING))
        title.style(Type.WARNING_TITLE)
        subtitle.style(Type.WARNING_TEXT)
        window.icon(R.drawable.warning, Tint.WHITE, 56).let { column.addView(it, 0) }
    }

    /** A large icon above the title. */
    protected fun badge(icon: Int) {
        val round = FrameLayout(window).apply {
            background = window.outlined(Tint.SOFT, 1000)
            addView(window.icon(icon), FrameLayout.LayoutParams(window.dp(40), window.dp(40), android.view.Gravity.CENTER))
        }
        column.addView(round, 0, LayoutParams(window.dp(Space.BADGE), window.dp(Space.BADGE)))
    }

    protected fun add(vararg parts: View) {
        for (part in parts) column.addView(part, part.layoutParams as? LayoutParams ?: LayoutParams(FILL, WRAP))
    }

    /** Shows that something goes on. */
    protected fun addRing() = add(window.ring().apply { layoutParams = LayoutParams(window.dp(40), window.dp(40)) })

    protected fun addButton(title: String, kind: Kind = Kind.SOFT, pressed: () -> Unit): Button {
        val button = window.button(title, kind, pressed)
        if (kind == Kind.MAIN) main = button
        addButtons(button)
        return button
    }

    protected fun addButtons(buttons: View) {
        inOrder += buttons
        this.buttons.addView(buttons, LayoutParams(FILL, WRAP))
    }

    /** A field in which the keyboard's button presses the main one. */
    protected fun addField(label: String, entry: Typed = Typed.PLAIN, changed: () -> Unit = {}): Field {
        val field = Field(window, label, entry, changed)
        field.box.setOnEditorActionListener { _, _, _ ->
            main?.takeIf { it.isEnabled && it.isThere }?.performClick()
            true
        }
        fields += field
        add(field)
        return field
    }

    protected fun remove(field: Field) {
        fields -= field
        column.removeView(field)
    }

    /** Opens the keyboard for the first field, if the screen is for typing. */
    open fun takeKeyboard() {
        val box = fields.firstOrNull()?.box ?: return
        box.requestFocus()
        openKeyboard(box)
    }

    protected fun openKeyboard(box: View) = box.post {
        window.getSystemService(InputMethodManager::class.java).showSoftInput(box, InputMethodManager.SHOW_IMPLICIT)
    }

    /** On a phone on its side, two buttons are beside each other, the main one at the end. That leaves more of the screen. */
    private fun place(width: Int) {
        val shown = inOrder.filter { it.isThere }
        val room = (minOf(width, window.dp(Space.COLUMN)) - 2 * window.dp(Space.EDGE) - window.dp(Space.SMALL)) / 2
        val isBeside = window.resources.configuration.screenHeightDp < 480 && shown.size == 2 &&
            shown.all { it is Button && it.run { paint.measureText(text.toString()) + paddingLeft + paddingRight <= room } }
        if (isBeside == (buttons.orientation == LinearLayout.HORIZONTAL)) return
        buttons.orientation = if (isBeside) LinearLayout.HORIZONTAL else LinearLayout.VERTICAL
        buttons.removeAllViews()
        for (button in if (isBeside) inOrder.reversed() else inOrder) buttons.addView(button, if (isBeside) LayoutParams(0, FILL, 1f) else LayoutParams(FILL, WRAP))
    }

    /** Where there's little room, such as on a phone on its side, the buttons are at the end of the column. */
    open fun arrange(width: Int, height: Int) {
        if (width <= 0 || height <= 0) return
        place(width)
        footer.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), 0)
        val isInside = footer.measuredHeight > height * 0.45
        val side = if (isInside) 0 else window.dp(Space.EDGE)
        buttons.setPaddingRelative(side, buttons.paddingTop, side, buttons.paddingBottom)
        fields.forEach { it.reveal() }
        val wanted: ViewGroup = if (isInside) column else root
        if (footer.parent === wanted) return
        (footer.parent as ViewGroup).removeView(footer)
        wanted.addView(footer)
    }

    protected val isInside get() = footer.parent === column

    /** How much of this height the buttons leave. */
    protected fun besideButtons(height: Int) = if (isInside) height else height - footer.measuredHeight
}
