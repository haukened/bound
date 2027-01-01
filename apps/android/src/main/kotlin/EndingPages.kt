package us.hauken.bound

import us.hauken.bound.engine.Act
import us.hauken.bound.engine.FoundDevice
import us.hauken.bound.engine.Home
import us.hauken.bound.engine.RecoveryStep
import us.hauken.bound.engine.RelayLeft
import us.hauken.bound.engine.RelayState
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.ShownConflict
import us.hauken.bound.engine.ShownVersion
import us.hauken.bound.engine.areRecoveryWords

// Two versions of the owner's devices, getting them back after losing all, and deleting the identity.

/** Says that the owner has to choose between two versions, and leads there. */
class ConflictCard(window: Window) {
    val root = window.card(Row.opening(window, "Sending paused") { window.go(Where.CONFLICT) }.apply { show("Devices changed twice") })

    fun show(home: Home) { root.isThere = home.conflict != null }
}

/** Says that the relay doesn't know the owner any more, most likely because of another device. */
class ForgottenCard(window: Window) {
    val root = window.card(Row.opening(window, "Your relay doesn't know you") { window.go(Where.RELAY) }.apply { show("Did you delete your identity on another device?") })

    fun show(home: Home) { root.isThere = home.relay?.state == RelayState.UNKNOWN }
}

/** Two devices made changes while apart. The owner chooses which to keep. */
class ConflictPage(window: Window) :
    Page(window, "Sending paused, devices changed twice", "If you didn't make both changes, someone else may have one of your devices.") {
    private val versions = window.stack(Space.GROUP)
    private val note = window.text("")
    private var conflict: ShownConflict? = null
    private var keepsThis: Boolean? = null
    private var choices = listOf<Pair<Boolean, ChoiceCard>>()
    private val keep = addButton("Keep this one", Kind.MAIN) { window.go(Where.SETTLE, flag = keepsThis == true) }
    private val again = addButton("Set up again", Kind.REMOVE) {
        window.ask("Set up this phone again?", "Remove it on your other device, then add it again.", "Set up again") { window.act(Act.StartAgain) }
    }

    init { add(versions, note) }

    override fun show(shown: Shown) {
        val now = shown.home?.conflict ?: return
        if (now != conflict) {
            // With only one to choose from, there's nothing to tap.
            if (conflict != null || keepsThis == null) keepsThis = if (now.thisDevice.canKeep == now.other.canKeep) null else now.thisDevice.canKeep
            conflict = now
            choices = listOf(true to card(now.thisDevice, true), false to card(now.other, false))
            versions.removeAllViews()
            for ((_, card) in choices) versions.addView(card)
        }
        mark()
        val canChoose = now.thisDevice.canKeep || now.other.canKeep
        note.show(now.note)
        keep.isThere = canChoose
        again.isThere = !canChoose
        again.allow(!shown.isBusy)
    }

    /** What can't be kept can't be chosen, but it still says what it is. */
    private fun card(version: ShownVersion, isThis: Boolean) =
        ChoiceCard(window, version.changes.map { it.title to "${it.origin.text}, ${Dates.moment(it.origin.time)}" }, if (!version.canKeep) null else ({
            keepsThis = isThis
            mark()
        }))

    private fun mark() {
        for ((isThis, card) in choices) card.isChosen = keepsThis == isThis
        keep.allow(keepsThis != null)
    }

    override fun keep() = mapOf("this" to keepsThis)
    override fun restore(kept: Map<String, Any?>) { keepsThis = kept["this"] as Boolean? }
}

/** Confirms the choice with the recovery key. */
class SettlePage(window: Window, keepsThis: Boolean) : Page(window, "Enter your 24 words") {
    override val isSecret = true
    private var isBusy = false
    private val words = addField("Recovery key", Typed.WORDS, ::allow)
    private val go = addButton("Continue", Kind.MAIN) { window.act(Act.Settle(keepsThis, words())) }

    private fun words() = words.text

    override fun show(shown: Shown) {
        isBusy = shown.isBusy
        allow()
    }

    private fun allow() { go.allow(!isBusy && hasAllWords(words.text)) }
}

/** Takes the recovery words, after the owner lost every device. */
class RecoverPage(window: Window) : Page(window, "Enter your 24 words") {
    override val isSecret = true
    private val words = addField("Recovery key", Typed.WORDS, ::allow)
    private val go = addButton("Continue", Kind.MAIN, ::check)

    init { words.text = window.path.words }

    private fun check() {
        // A typo is found here, before the relay hears anything.
        if (!areRecoveryWords(words.text)) return words.say("Wrong words")
        window.path.words = words.text
        window.go(Where.FIND_DEVICES)
    }

    private fun allow() { go.allow(hasAllWords(words.text)) }
}

/** Asks where the relay is, and finds the owner's devices there. */
class FindDevicesPage(window: Window) :
    Page(window, "Enter your relay's address", "Your relay has a list of your devices. Without a relay, you have to set up Bound again.") {
    private var isBusy = false
    private val address = addField("Address", Typed.ADDRESS, ::allow)
    private val go = addButton("Continue", Kind.MAIN, ::find)

    private fun find() {
        address.sayAgain()
        window.act(Act.FindDevices(window.path.words, address.text))
    }

    override fun show(shown: Shown) {
        isBusy = shown.isBusy
        address.hear((shown.recovery as? RecoveryStep.Asking)?.addressProblem)
        allow()
    }

    private fun allow() { go.allow(!isBusy && address.text != "") }
}

/** The owner's old devices, to remove those that are lost while this phone joins. */
class LostDevicesPage(window: Window, devices: List<FoundDevice>) : Page(window, "Remove lost devices", "They won't get any more of your files.") {
    private val lost = devices.map { it.id.toHexString() }.toMutableSet()
    private val rows = devices.associate { it.id.toHexString() to SwitchRow(window, it.name) { isLost -> mark(it, isLost) } }
    private val go = addButton("Continue", Kind.MAIN) { window.act(Act.Recover(window.path.name, devices.map { it.id }.filter { it.toHexString() in lost })) }

    init {
        add(window.card(*rows.values.toTypedArray()))
        draw()
    }

    private fun mark(device: FoundDevice, isLost: Boolean) {
        if (isLost) lost += device.id.toHexString() else lost -= device.id.toHexString()
        draw()
    }

    private fun draw() = rows.forEach { (id, row) -> row.show(id in lost) }

    override fun show(shown: Shown) { go.allow(!shown.isBusy) }

    override fun keep() = mapOf("lost" to lost.toList())

    @Suppress("UNCHECKED_CAST")
    override fun restore(kept: Map<String, Any?>) {
        lost.clear()
        lost += kept["lost"] as List<String>
        draw()
    }
}

class RecoveredPage(window: Window) : Page(window, "Recovered") {
    override val cancel: () -> Unit = { window.act(Act.StopRecovering) }

    init {
        add(window.text("Files that were waiting are gone. Send them again."))
        addButton("Done", Kind.MAIN) { cancel() }
    }
}

/** Says what goes and what stays, before the owner confirms it. */
class DeleteIdentityPage(window: Window) : Page(window, "Delete your identity?", "Nobody can undo this, not even with your recovery key.") {
    private fun row(title: String, detail: String) = Row(window, title).apply { show(detail) }

    private val relay = row("At your relay", "Everything about you is deleted, also files that still wait.")
    private val others = row("Your other devices", "They have the same identity, so it ends for them too. Then delete it on each. To drop only one device, remove it instead.")
    private val delete = addButton("Delete", Kind.REMOVE) { window.act(Act.DeleteIdentity) }

    init {
        add(
            window.card(row("On this phone", "Your keys, people, history and settings are deleted."), relay, others),
            window.card(row("What stays", "Files saved to Photos or Downloads, and what people already have from you.")),
        )
    }

    override fun show(shown: Shown) {
        val home = shown.home ?: return
        relay.isThere = home.relay != null
        others.isThere = home.devices.any { !it.isThisDevice }
        delete.allow(!shown.isBusy)
    }
}

class DeletingPage(window: Window) : Page(window, "Deleting", "Keep Bound open.") {
    init { addRing() }
}

/** A relay couldn't delete everything, or Bound was closed meanwhile. */
class NotDeletedPage(window: Window, left: List<RelayLeft>) : Page(window, "Not deleted yet", if (left.isEmpty()) "It didn't finish." else null) {
    override val cancel: () -> Unit = { window.act(Act.StopDeleting) }
    private val buttons = listOf(
        addButton("Try again", Kind.MAIN) { window.act(Act.DeleteIdentity) },
        addButton("Delete only on this phone", Kind.REMOVE) { window.act(Act.DeleteOnlyHere) },
        addButton("Cancel") { cancel() },
    )

    init {
        if (left.isNotEmpty()) add(window.card(*left.map { relay -> Row(window, relay.name).apply { show(relay.why) } }.toTypedArray()))
        val keeps = if (left.size > 1) "these relays keep" else "your relay may keep"
        add(window.text("If you delete it only on this phone, $keeps your IDs and waiting files until the operator removes you."))
    }

    override fun show(shown: Shown) = buttons.forEach { it.allow(!shown.isBusy) }
}
