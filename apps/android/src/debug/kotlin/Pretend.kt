package us.hauken.bound

import us.hauken.bound.engine.Adding
import us.hauken.bound.engine.AddingRelay
import us.hauken.bound.engine.AddingRelayStep
import us.hauken.bound.engine.AddingStep
import us.hauken.bound.engine.Dated
import us.hauken.bound.engine.Deletion
import us.hauken.bound.engine.Entry
import us.hauken.bound.engine.Home
import us.hauken.bound.engine.JustAdded
import us.hauken.bound.engine.Problem
import us.hauken.bound.engine.Purpose
import us.hauken.bound.engine.RelayLeft
import us.hauken.bound.engine.RelayState
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.ShownConflict
import us.hauken.bound.engine.ShownDevice
import us.hauken.bound.engine.ShownListChange
import us.hauken.bound.engine.ShownPeople
import us.hauken.bound.engine.ShownPerson
import us.hauken.bound.engine.ShownRelay
import us.hauken.bound.engine.ShownVersion
import us.hauken.bound.engine.Stage

/** Shows screens that are hard to bring about, for pictures of them. */
object Pretend {
    var window: Window? = null

    /** @param name of the screen, or empty for how things are. */
    fun start(name: String): Boolean {
        val (place, change) = if (name == "") null to null else screens[name] ?: return false
        val window = window ?: return false
        Bound.platform = locks[name]?.let { lock -> object : Platform by PlainPlatform { override val lock = lock } } ?: PlainPlatform
        window.runOnUiThread {
            window.path.clear()
            if (name == "people-many") window.path.tab = Tab.PEOPLE
            place?.let { window.path.places += it }
            Bound.pretends = change
            Bound.changed()
        }
        return true
    }

    private val id = byteArrayOf(1)

    private val locks = mapOf("lock-none" to Lock.NONE, "lock-lost" to Lock.LOST, "lock-others" to Lock.LOST, "lock-key" to Lock.LOST, "lock-over" to Lock.LOST)

    /** Changes what belongs to the owner, and nothing if there's no owner. */
    private fun with(change: (Home) -> Home): (Shown) -> Shown = { it.copy(home = it.home?.let(change)) }

    private fun relay(state: RelayState) = ShownRelay(
        "relay.example", state, "Doesn't know you",
        "If you deleted your identity on another device, delete it here too. If not, remove the relay, then add it again with a new code.",
        "1.2 of 20 GB", "This relay only takes files from your own devices", "Remove relay.example?", "Your devices can then send only when they're near each other.",
    )

    private fun person(id: Int, name: String, status: String?, needsApproval: Boolean = false, hasNamesake: Boolean = false) = ShownPerson(
        id = byteArrayOf(id.toByte()), name = name, theirName = name, newName = null, status = status, paused = null, needsApproval = needsApproval,
        isNearby = false, canSend = true, added = 1_790_000_000u, hasNamesake = hasNamesake, lastContact = 1_795_000_000u, sendsThrough = "Only nearby",
        devices = "2 devices", news = null, changes = listOf(), ifRemoved = "You can't send each other files any more. Files already saved stay.",
    )

    private val people = ShownPeople(
        ownName = "Sam", asksOwnName = false, canChange = true, toApprove = null, needsCheck = false, justAdded = null, all = listOf(
            person(1, "Anna", "Sending paused", needsApproval = true, hasNamesake = true),
            person(3, "Anna", "Nearby", hasNamesake = true),
            person(2, "Christopher Montgomery-Featherstonehaugh", "Added a device", needsApproval = true).copy(
                newName = "Chris", news = Dated("Added a device with the recovery key", 1_795_000_000u), changes = listOf(Dated("Device added", 1_795_000_000u)),
                paused = Problem("Sending to Christopher Montgomery-Featherstonehaugh paused", "The device that added them was removed or limited."),
            ),
        ),
    )

    private fun conflict(canKeep: Boolean) = ShownConflict(
        ShownVersion(listOf(ShownListChange("Removed My Mac", Dated("My phone", 1_795_000_000u)), ShownListChange("Added Sam's tablet", Dated("My phone", 1_795_000_100u))), canKeep),
        ShownVersion(listOf(ShownListChange("Limited My phone", Dated("My Mac", 1_795_000_000u))), canKeep),
        if (canKeep) null else "Both were confirmed with your recovery key. Set up one of these devices again.",
    )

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
        "relay-wrong" to (null to { it.copy(addingRelay = AddingRelay(false, AddingRelayStep.Wrong("This code isn't for a relay"))) }),
        "relay-state" to (Place(Where.RELAY) to with { it.copy(relay = relay(RelayState.UNKNOWN)) }),
        "forgotten" to (null to with { it.copy(relay = relay(RelayState.UNKNOWN)) }),
        "people-many" to (null to with { it.copy(people = people.copy(toApprove = "Keep these people?")) }),
        "person-news" to (Place(Where.PERSON, "02") to with { it.copy(people = people) }),
        "approve-people" to (Place(Where.APPROVE_PEOPLE) to with { it.copy(people = people.copy(toApprove = "Keep these people?")) }),
        "person-replaces" to (null to with { it.copy(people = people.copy(justAdded = JustAdded(byteArrayOf(1), "Anna", listOf(byteArrayOf(3))))) }),
        "conflict" to (Place(Where.CONFLICT) to with { it.copy(isInConflict = true, conflict = conflict(true)) }),
        "conflict-stuck" to (Place(Where.CONFLICT) to with { it.copy(isInConflict = true, conflict = conflict(false)) }),
        "lock-none" to (null to { it }),
        "lock-lost" to (null to { it }),
        "lock-others" to (Place(Where.LOCK) to with { it.copy(devices = it.devices + device("My Mac")) }),
        "lock-key" to (Place(Where.LOCK) to with { it.copy(devices = it.devices.take(1), recoveryKeySaved = true, relay = relay(RelayState.ONLINE)) }),
        "lock-over" to (Place(Where.LOCK) to with { it.copy(devices = it.devices.take(1), recoveryKeySaved = false, relay = null) }),
        "deleting" to (null to { it.copy(deletion = Deletion.Running) }),
        "not-deleted" to (null to { it.copy(deletion = Deletion.Stopped(listOf(RelayLeft("relay.example", "Offline")))) }),
        "problem" to (null to { it.copy(problem = Problem("Not sent, names too long", "Use shorter names or fewer folders inside each other.")) }),
        "many" to (null to { shown -> shown.copy(home = shown.home?.let { home ->
            home.copy(recoveryKeySaved = false, devices = home.devices + device("My Mac", true) + device("The old tablet in the kitchen that nobody has used for years", true).copy(id = byteArrayOf(2), inHardware = false))
        }) }),
    )
}
