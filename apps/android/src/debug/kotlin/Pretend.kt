package us.hauken.bound

import us.hauken.bound.engine.Adding
import us.hauken.bound.engine.AddingStep
import us.hauken.bound.engine.Entry
import us.hauken.bound.engine.Problem
import us.hauken.bound.engine.Purpose
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.ShownDevice
import us.hauken.bound.engine.Stage

/** Shows screens that are hard to bring about, for pictures of them. */
object Pretend {
    var window: Window? = null

    /** @param name of the screen, or empty for how things are. */
    fun start(name: String): Boolean {
        val (place, change) = if (name == "") null to null else screens[name] ?: return false
        val window = window ?: return false
        window.runOnUiThread {
            window.path.clear()
            place?.let { window.path.places += it }
            Bound.pretends = change
            Bound.changed()
        }
        return true
    }

    private val id = byteArrayOf(1)

    private fun device(name: String, isNearby: Boolean = false) = ShownDevice(
        id = id, name = name, isThisDevice = false, isNearby = isNearby, lastContact = 1_795_000_000u, added = 1_790_000_000u,
        inHardware = true, isOutdated = false, sends = true, receives = true, usesRelay = true,
    )

    private fun adding(purpose: Purpose, step: AddingStep, entry: Entry = Entry.TYPE): Pair<Place?, (Shown) -> Shown> =
        null to { it.copy(adding = Adding(purpose, entry, step)) }

    private val screens: Map<String, Pair<Place?, (Shown) -> Shown>> = mapOf(
        "failed" to (null to { it.copy(stage = Stage.FAILED) }),
        "loading" to (null to { it.copy(stage = Stage.LOADING) }),
        "removed" to (null to { it.copy(stage = Stage.REMOVED) }),
        "words" to (null to { it.copy(words = List(23) { "abandon" } + "art") }),
        "code" to adding(Purpose.OWN_DEVICE, AddingStep.Code("bound:AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8gISIjJCUmJygpKissLS4vMDEyMzQ1Njc4OTo7PD0"), Entry.SHOW_CODE),
        "digits" to adding(Purpose.OWN_DEVICE, AddingStep.Digits("40718265"), Entry.SHOW_DIGITS),
        "typing" to adding(Purpose.PERSON, AddingStep.Typing),
        "connecting" to adding(Purpose.OWN_DEVICE, AddingStep.Connecting),
        "ask-device" to adding(Purpose.OWN_DEVICE, AddingStep.Asking("Add Sam's tablet?", null, "Add")),
        "ask-person" to adding(Purpose.PERSON, AddingStep.Asking("Add Anna?", "You can send each other files.", "Add")),
        "approve" to adding(Purpose.THIS_DEVICE, AddingStep.WaitingFor("My iPhone")),
        "ended" to adding(Purpose.OWN_DEVICE, AddingStep.Ended(Problem("Not added, code expired", null), true)),
        "warning" to adding(Purpose.OWN_DEVICE, AddingStep.Warning("Codes don't match", "Someone may be trying to get in between your devices. Nothing was added.")),
        "added" to adding(Purpose.OWN_DEVICE, AddingStep.Added("Sam's tablet", listOf(device("My old phone"), device("My Mac").copy(id = byteArrayOf(2))))),
        "problem" to (null to { it.copy(problem = Problem("Not sent, names too long", "Use shorter names or fewer folders inside each other.")) }),
        "many" to (null to { shown -> shown.copy(home = shown.home?.let { home ->
            home.copy(recoveryKeySaved = false, devices = home.devices + device("My Mac", true) + device("The old tablet in the kitchen that nobody has used for years", true).copy(id = byteArrayOf(2), inHardware = false))
        }) }),
    )
}
