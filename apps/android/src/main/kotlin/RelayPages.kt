package us.hauken.bound

import us.hauken.bound.engine.Act
import us.hauken.bound.engine.AddingRelay
import us.hauken.bound.engine.AddingRelayStep
import us.hauken.bound.engine.Home
import us.hauken.bound.engine.RelayState
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.ShownRelay

/** Adding a relay, from its code to the result. */
fun chooseAddingRelay(window: Window, adding: AddingRelay, identity: String): Pair<Any, () -> Page> = when (val step = adding.step) {
    AddingRelayStep.Scanning -> "relay scan" to { RelayScanPage(window, adding.isOffered) }
    is AddingRelayStep.Wrong -> step to { RelayWrongPage(window, step.title) }
    is AddingRelayStep.Code -> "relay code" to { RelayCodePage(window, adding.isOffered) }
    is AddingRelayStep.Asking -> step to { UseRelayPage(window, step) }
    is AddingRelayStep.Added -> step to { RelayAddedPage(window, step, identity) }
}

/** The owner's relay and whether it can be reached, or the way to add one. */
class RelayCard(window: Window) {
    private val first = Row(window, "Add a relay")
    private val add = Row.opening(window, "Add a relay") { window.act(Act.AddRelay) }
    private val open = Row.opening(window, "Relay") { window.go(Where.RELAY) }
    val root = window.card(first, add, open)

    // The relay is for the day when all devices are lost, and only the key helps then.
    init { first.show("Save your recovery key first") }

    fun show(home: Home) {
        open.isThere = home.relay != null
        open.show(value = home.relay?.status)
        add.isThere = home.relay == null && home.recoveryKeySaved
        first.isThere = home.relay == null && !home.recoveryKeySaved
    }
}

class RelayPage(window: Window) : Page(window, "Relay") {
    private val address = Row(window, "Address")
    private val status = Row(window, "Status")
    private val storage = Row(window, "Storage")
    private val help = window.text("")
    private val note = window.text("")
    private val remove = addButton("Remove", Kind.REMOVE) {
        relay?.let { window.ask(it.removeTitle, it.removeDetail, "Remove") { window.act(Act.RemoveRelay) } }
    }
    private var relay: ShownRelay? = null

    init { add(window.card(address, status, storage), help, note) }

    override fun show(shown: Shown) {
        val home = shown.home ?: return
        val now = home.relay ?: return
        if (now.state == RelayState.ONLINE && relay?.state != RelayState.ONLINE) window.act(Act.AskRelayUsage)
        relay = now
        address.show(value = now.address)
        status.show(value = now.status)
        storage.isThere = now.storage != null
        storage.show(value = now.storage)
        help.show(now.help)
        note.show(now.note)
        remove.isThere = home.canChangeDevices
        remove.allow(!shown.isBusy)
    }
}

/** A screen on the way, which going back leaves. During setup, that goes on without a relay. */
abstract class AddingRelayPage(window: Window, title: String, subtitle: String? = null) : Page(window, title, subtitle) {
    override val cancel: () -> Unit = { window.act(Act.StopAddingRelay) }

    protected fun addCancel(isOffered: Boolean) = addButton(if (isOffered) "Skip" else "Cancel") { cancel() }
}

class RelayScanPage(window: Window, isOffered: Boolean) : AddingRelayPage(window, "Add a relay") {
    override val isSecret = true
    private val finder = Finder(window, "that your relay shows")

    init {
        add(finder)
        addButtons(finder.settings)
        addButton("Enter code") { window.act(Act.TypeRelayCode) }
        addCancel(isOffered)
    }

    override fun show(shown: Shown) = showTitle(if (finder.look()) "Add a relay" else "Camera is off")

    override fun arrange(width: Int, height: Int) {
        super.arrange(width, height)
        finder.arrange(besideButtons(height))
    }
}

/** Takes the code as text. */
class RelayCodePage(window: Window, isOffered: Boolean) : AddingRelayPage(window, if (Bound.hasCamera) "Enter code" else "Add a relay") {
    override val isSecret = true
    private val code = addField("Code from your relay", Typed.CODE, ::allow)
    private val go = addButton("Continue", Kind.MAIN, ::take)

    init {
        addCancel(isOffered)
        allow()
    }

    private fun take() {
        code.sayAgain()
        window.act(Act.TakeRelayCode(code.text))
    }

    override fun show(shown: Shown) = code.hear((shown.addingRelay?.step as? AddingRelayStep.Code)?.problem)

    private fun allow() { go.allow(code.text.isNotBlank()) }
}

/** What the camera saw can't be used. */
class RelayWrongPage(window: Window, title: String) : AddingRelayPage(window, title) {
    init { addButton("Start again", Kind.MAIN) { window.act(Act.AnswerRelay(false)) } }
}

/** Use the relay that the code is from? */
class UseRelayPage(window: Window, asks: AddingRelayStep.Asking) : Page(window, asks.title, asks.detail) {
    override val cancel: () -> Unit = { window.act(Act.AnswerRelay(false)) }
    private val use = addButton("Use", Kind.MAIN) { window.act(Act.AnswerRelay(true)) }

    init { addButton("Cancel") { cancel() } }

    override fun show(shown: Shown) { use.allow(!shown.isBusy) }
}

class RelayAddedPage(window: Window, added: AddingRelayStep.Added, identity: String) : AddingRelayPage(window, "Relay added", added.address) {
    init {
        add(window.text(added.detail))
        addButton("Done", Kind.MAIN) { cancel() }
        addButton("Print") { Paper.printRelay(window, added.address, identity) }
    }
}
