package us.hauken.bound

import android.widget.LinearLayout.LayoutParams
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Problem
import us.hauken.bound.engine.Receiver
import us.hauken.bound.engine.ReceiverKind
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.ToSend

/** Files from other apps are copied first, which can take a while. */
class PreparingPage(window: Window) : Page(window, "Preparing") {
    private val progress = Progress(window, 8).apply { contentDescription = "Progress" }
    override val cancel: () -> Unit = { window.picker.stop() }

    init {
        add(progress)
        addButton("Cancel") { cancel() }
    }

    override fun show(shown: Shown) {
        progress.show(window.picker.part)
        progress.postDelayed({ if (progress.isAttachedToWindow) progress.show(window.picker.part) }, 200)
    }
}

/** "Send to": the files and folders that were picked, who can get them, and how long it may take. */
class SendPage(window: Window, private var toSend: ToSend, hours: UInt) : Page(window, "Send to") {
    private val picture = Picture(window, 56)
    private val name = window.text(null, Type.STRONG)
    private val detail = window.text(null, Type.SECONDARY)
    private val leftOut = window.text(null)
    private val leftOutGroup = window.stack(Space.TINY, leftOut, window.text("Links that lead outside, for example.", Type.SECONDARY)).apply { isScreenReaderFocusable = true }
    private val devicesTitle = window.text("Devices", Type.GROUP)
    private val devices = Many(window.card(), { it.id.toHexString() }, ::choice)
    private val devicesGroup = window.stack(Space.SMALL, devicesTitle, devices.root)
    private val onlyOwnDevices = window.text(null)
    private val people = Many(window.card(), { it.id.toHexString() }, ::choice)
    private val search = Field(window, "Search", Typed.PLAIN) { find() }
    private val warning = window.text(null)
    private val peopleGroup = window.stack(Space.SMALL, window.text("People", Type.GROUP), onlyOwnDevices, search, people.root, warning)
    private val expires: MenuRow<UInt> = MenuRow.expiry(window, "Expires") { expires(it) }
    private var chosen = toSend.receiver
    override val cancel: () -> Unit = { window.act(Act.Unpick) }
    private val send = addButton("Send", Kind.MAIN) { window.act(Act.Send(chosen!!, expires.chosen!!, toSend.pick)) }

    init {
        val texts = window.stack(Space.TINY, name, detail)
        val line = window.stack(Space.MEDIUM, picture, texts, isLine = true).apply {
            gravity = android.view.Gravity.CENTER_VERTICAL
            isScreenReaderFocusable = true
        }
        texts.layoutParams = LayoutParams(0, WRAP, 1f)
        add(line, leftOutGroup, devicesGroup, peopleGroup, window.card(expires.root))
        addButton("Cancel") { cancel() }
        expires.show(hours)
    }

    private fun expires(hours: UInt) = expires.show(hours)

    private fun choice(receiver: Receiver): Pair<ChoiceRow, (Receiver) -> Unit> {
        val icon = if (receiver.kind == ReceiverKind.PERSON) R.drawable.person else R.drawable.devices
        val row = ChoiceRow(window, receiver.name, icon) {
            chosen = receiver.id
            show()
        }
        return row to {
            row.show(it.problem ?: it.detail, it.added?.let { added -> "Added ${Dates.shown(added)}" }, it.name)
            row.isChosen = isChosen(it)
            row.allow(canGet(it))
        }
    }

    private fun isChosen(receiver: Receiver) = receiver.id.contentEquals(chosen)
    private fun canGet(receiver: Receiver) = receiver.problem == null && (receiver.kind != ReceiverKind.PERSON || toSend.onlyOwnDevices == null)

    override fun show(shown: Shown) {
        toSend = shown.toSend ?: return
        show(shown.isBusy)
    }

    private fun show(isBusy: Boolean = false) {
        picture.show(toSend.thumbnail, toSend.hasFolder)
        name.show(toSend.title)
        detail.show(toSend.detail)
        leftOutGroup.isThere = toSend.leftOut != null
        leftOut.show(toSend.leftOut)
        val (persons, own) = toSend.receivers.partition { it.kind == ReceiverKind.PERSON }
        devicesGroup.isThere = own.isNotEmpty()
        devices.show(own)
        // With nobody else, there's nothing to tell apart.
        devicesTitle.isThere = persons.isNotEmpty()
        peopleGroup.isThere = persons.isNotEmpty()
        onlyOwnDevices.show(toSend.onlyOwnDevices)
        // Fewer are found at a glance.
        search.isThere = persons.size > 8
        find()
        warning.show(toSend.receivers.find(::isChosen)?.warning)
        send.allow(!isBusy && toSend.receivers.any { isChosen(it) && canGet(it) })
    }

    /** Whoever is chosen stays there. */
    private fun find() {
        val found = toSend.receivers.filter { it.kind == ReceiverKind.PERSON && (it.name.contains(search.text.trim(), ignoreCase = true) || isChosen(it)) }
        people.show(found)
        people.root.isThere = found.isNotEmpty()
    }

    override fun keep() = mapOf("chosen" to chosen, "hours" to expires.chosen, "search" to search.text)

    override fun restore(kept: Map<String, Any?>) {
        chosen = kept["chosen"] as ByteArray?
        expires.show(kept["hours"] as UInt?)
        search.text = kept["search"] as String
    }
}

/** Nothing can be encrypted for a person yet, so the files have to stay until it can. */
class WaitsPage(window: Window, waits: Problem) : Page(window, waits.title) {
    override val cancel: () -> Unit = { window.act(Act.Unpick) }

    init {
        waits.detail?.let { add(window.text(it)) }
        addButton("Cancel") { cancel() }
    }
}
