package us.hauken.bound

import android.view.Gravity
import android.view.View
import android.view.View.MeasureSpec
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.isUsable

class LoadingPage(window: Window) : Page(window)

class FailedPage(window: Window) : Page(window, "Bound can't open its data") {
    init {
        add(window.text("Restart this phone, then try again."))
        addButton("Retry", Kind.MAIN) { if (Bound.hasFailed) Bound.start() else window.act(Act.OpenAgain) }
    }
}

class RemovedPage(window: Window) : Page(window, "This phone was removed") {
    private val again = addButton("Start again", Kind.MAIN) { window.act(Act.StartAgain) }

    init { add(window.text("Another of your devices removed it.")) }

    override fun show(shown: Shown) = again.allow(!shown.isBusy)
}

/** The first start: a new identity, joining one that's on another device, or getting one back. */
class SetupPage(window: Window) : Page(window) {
    private val middle = FrameLayout(window)

    init {
        val wordmark = ImageView(window).apply {
            setImageResource(R.drawable.wordmark)
            contentDescription = "Bound"
        }
        middle.addView(wordmark, FrameLayout.LayoutParams(window.dp(220), WRAP, Gravity.CENTER))
        add(middle)
        addButton("Set up", Kind.MAIN) { window.go(Where.NAME_THIS) }
        addButton("Add this phone") { window.go(Where.JOIN) }
        addButton("Use recovery key") { window.go(Where.RECOVER) }
    }

    override fun arrange(width: Int, height: Int) {
        super.arrange(width, height)
        middle.minimumHeight = height * (if (isInside) 40 else 65) / 100
    }
}

class NamePage(window: Window, private val named: (String) -> Unit) : Page(window, "Name this phone") {
    private var isBusy = false
    private val name = addField("Name", Typed.NAME, ::allow)
    private val go = addButton("Continue", Kind.MAIN) { named(name.text) }

    init { name.text = "My phone" }

    override fun show(shown: Shown) {
        isBusy = shown.isBusy
        allow()
    }

    private fun allow() { go.allow(!isBusy && isUsable(name.text)) }
}

/** Shows the recovery words, numbered and read down each column. */
class WordsPage(window: Window, words: List<String>, identity: String) : Page(window, "Recovery key") {
    override val isSecret = true

    init {
        add(window.text("Write these ${words.size} words down. Bound can't recover them."), WordList(window, words))
        addButton("Continue", Kind.MAIN) { window.go(Where.CHECK_WORDS) }
        addButtons(SideBySide(window, window.button("Print") { Paper.printKey(window, words, identity) }, window.button("Later") { window.act(Act.WordsLater) }))
    }
}

/** In as many columns as there's room for, up to three. */
private class WordList(context: android.content.Context, private val words: List<String>) : LinearLayout(context) {
    private val items = words.mapIndexed { place, word ->
        val number = context.text("${place + 1}", Type.SUBTITLE).apply {
            fontFeatureSettings = "tnum"
            gravity = Gravity.END
            minWidth = paint.measureText("24").toInt() + 1
        }
        context.stack(Space.SMALL, number, context.text(word, Type.STRONG), isLine = true).apply {
            contentDescription = "${place + 1} $word"
            isScreenReaderFocusable = true
            for (part in 0 until childCount) getChildAt(part).hide()
        }
    }
    private var columns = 0

    init {
        background = context.outlined(Tint.CARD)
        pad(Space.MEDIUM)
        spaced(Space.MEDIUM)
    }

    override fun onMeasure(width: Int, height: Int) {
        val widest = items.maxOf { it.measure(0, 0); it.measuredWidth }
        val gap = context.dp(Space.MEDIUM)
        val room = MeasureSpec.getSize(width) - paddingStart - paddingEnd
        arrange(listOf(3, 2).firstOrNull { it * (widest + gap) - gap <= room } ?: 1)
        super.onMeasure(width, height)
    }

    private fun arrange(count: Int) {
        if (count == columns) return
        columns = count
        for (place in 0 until childCount) (getChildAt(place) as LinearLayout).removeAllViews()
        removeAllViews()
        for (column in items.chunked((words.size + count - 1) / count)) addView(context.stack(6, *column.toTypedArray<View>()), LayoutParams(0, WRAP, 1f))
    }
}

/** Asks for three of the words back. */
class CheckWordsPage(window: Window, private val words: List<String>) : Page(window) {
    override val isSecret = true
    private var asked = listOf<Int>()
    private val answers = mutableListOf<Field>()
    private val go = addButton("Continue", Kind.MAIN, ::check)

    init { ask(words.indices.shuffled().take(3).sorted()) }

    private fun ask(places: List<Int>) {
        asked = places
        showTitle("Enter words ${places[0] + 1}, ${places[1] + 1} and ${places[2] + 1}")
        for (place in places) answers += addField("Word ${place + 1}", Typed.WORD, ::allow)
        allow()
    }

    private fun allow() { go.allow(answers.all { it.text.isNotBlank() }) }

    private fun check() {
        val wrong = answers.filterIndexed { place, answer -> answer.text.trim().lowercase(java.util.Locale.ROOT) != words[asked[place]] }
        for (answer in wrong) answer.say("Wrong word")
        if (wrong.isEmpty()) window.act(Act.WordsSaved) else wrong[0].box.requestFocus()
    }

    override fun keep() = mapOf("asked" to asked, "answers" to answers.map { it.text })

    @Suppress("UNCHECKED_CAST")
    override fun restore(kept: Map<String, Any?>) {
        for (answer in answers) remove(answer)
        answers.clear()
        ask(kept["asked"] as List<Int>)
        answers.zip(kept["answers"] as List<String>).forEach { (answer, text) -> answer.text = text }
    }
}

/** Asks for the current words, then swaps them for new ones. */
class ReplaceKeyPage(window: Window) : Page(window, "Replace recovery key") {
    override val isSecret = true
    private var isBusy = false
    private val words: Field
    private val replace = addButton("Replace", Kind.MAIN) { window.act(Act.ReplaceRecoveryKey(words())) }

    init {
        add(window.text("Your old recovery key will stop working."))
        words = addField("Current 24 words", Typed.WORDS, ::allow)
        add(window.text("Without these words it can't be replaced. You'd have to set up Bound again.", Type.SECONDARY))
    }

    private fun words() = words.text

    override fun show(shown: Shown) {
        isBusy = shown.isBusy
        allow()
    }

    private fun allow() { replace.allow(!isBusy && hasAllWords(words.text)) }
}

fun hasAllWords(words: String) = words.split(Regex("\\s+")).count { it != "" } >= 24
