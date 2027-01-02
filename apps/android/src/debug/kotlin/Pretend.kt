package us.hauken.bound

import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Adding
import us.hauken.bound.engine.AddingRelay
import us.hauken.bound.engine.AddingRelayStep
import us.hauken.bound.engine.AddingStep
import us.hauken.bound.engine.CannotConfirm
import us.hauken.bound.engine.Dated
import us.hauken.bound.engine.Deletion
import us.hauken.bound.engine.Entry
import us.hauken.bound.engine.FoundDevice
import us.hauken.bound.engine.Home
import us.hauken.bound.engine.JustAdded
import us.hauken.bound.engine.Menu
import us.hauken.bound.engine.Moved
import us.hauken.bound.engine.Problem
import us.hauken.bound.engine.Purpose
import us.hauken.bound.engine.Question
import us.hauken.bound.engine.Receiver
import us.hauken.bound.engine.ReceiverKind
import us.hauken.bound.engine.RecoveryStep
import us.hauken.bound.engine.RelayLeft
import us.hauken.bound.engine.RelayState
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.ShownButton
import us.hauken.bound.engine.ShownConflict
import us.hauken.bound.engine.ShownDevice
import us.hauken.bound.engine.ShownFile
import us.hauken.bound.engine.ShownListChange
import us.hauken.bound.engine.ShownPeople
import us.hauken.bound.engine.ShownPerson
import us.hauken.bound.engine.ShownRelay
import us.hauken.bound.engine.ShownVersion
import us.hauken.bound.engine.Stage
import us.hauken.bound.engine.ToSend

/** Shows screens that are hard to bring about, for pictures of them. */
object Pretend {
    var window: Window? = null

    /** @param name of the screen, or empty for how things are. */
    fun start(name: String): Boolean {
        val window = window ?: return false
        if (name == "") {
            show(window, null, null)
            return true
        }
        val (place, change) = screens[name] ?: early[name] ?: return false
        val base = if (name in early) Shown::asNew else Shown::asReady
        val wanted = { now: Shown -> change(base(now)) }
        // A window forgets where it was once it's at another stage.
        if (Bound.shown?.stage != Bound.shown?.let(wanted)?.stage) {
            show(window, null, wanted)
            Thread.sleep(300)
        }
        show(window, place, wanted, tabs[name] ?: Tab.HOME)
        return true
    }

    private fun show(window: Window, place: Place?, change: ((Shown) -> Shown)?, tab: Tab = Tab.HOME) = window.runOnUiThread {
        window.path.clear()
        window.path.tab = tab
        // There's only one way to this one.
        if (place?.where == Where.FIND_DEVICES) window.path.places += Place(Where.RECOVER)
        place?.let { window.path.places += it }
        Bound.pretends = change
        Bound.changed()
    }

    private val tabs = mapOf("people" to Tab.PEOPLE, "people-none" to Tab.PEOPLE, "history" to Tab.HISTORY, "history-none" to Tab.HISTORY, "you" to Tab.YOU)

    private val id = byteArrayOf(1)

    private fun lost(wayOn: String, button: String? = null, asks: Question? = null) = with {
        it.copy(cannotConfirm = CannotConfirm(
            "This phone can't confirm changes anymore", "Its screen lock was removed, and Android then deleted the key for that.",
            wayOn, button?.let { label -> ShownButton(label, asks, Act.StartAgain) }))
    }

    /** Changes what belongs to the owner. */
    private fun with(change: (Home) -> Home): (Shown) -> Shown = { it.copy(home = it.home?.let(change)) }

    private fun relay(state: RelayState) = ShownRelay(
        "relay.example", state, "Doesn't know you",
        "If you deleted your identity on another device, delete it here too. If not, remove the relay, then add it again with a new code.",
        "1.2 of 20 GB", "This relay only takes files from your own devices", "Remove relay.example?", "Your devices can then send only when they're near each other.",
    )

    private fun person(id: Int, name: String, status: String?, needsApproval: Boolean = false, hasNamesake: Boolean = false) = ShownPerson(
        id = byteArrayOf(id.toByte()), name = name, theirName = name, newName = null, status = status, paused = null, needsApproval = needsApproval,
        isNearby = false, canSend = true, added = 1_790_000_000u, hasNamesake = hasNamesake, lastContact = 1_795_000_000u, sendsThrough = "Only nearby",
        devices = "2 devices", news = null, changes = listOf(), ifRemoved = "You can't send each other files anymore. Files already saved stay.",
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
        inHardware = true, isOutdated = false, canSend = true, sends = true, receives = true, usesRelay = true,
    )

    private fun adding(purpose: Purpose, step: AddingStep, entry: Entry = Entry.TYPE): Pair<Place?, (Shown) -> Shown> =
        null to { it.copy(adding = Adding(purpose, entry, step)) }

    private val screens: Map<String, Pair<Place?, (Shown) -> Shown>> = mapOf(
        "check-words" to (Place(Where.CHECK_WORDS) to { it.copy(words = List(23) { "abandon" } + "art") }),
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
        "people" to (null to with { it.copy(people = people.copy(toApprove = "Keep these people?")) }),
        "person-news" to (Place(Where.PERSON, "02") to with { it.copy(people = people) }),
        "approve-people" to (Place(Where.APPROVE_PEOPLE) to with { it.copy(people = people.copy(toApprove = "Keep these people?")) }),
        "person-replaces" to (null to with { it.copy(people = people.copy(justAdded = JustAdded(byteArrayOf(1), "Anna", listOf(byteArrayOf(3))))) }),
        "conflict" to (Place(Where.CONFLICT) to with { it.copy(isInConflict = true, conflict = conflict(true)) }),
        "conflict-stuck" to (Place(Where.CONFLICT) to with { it.copy(isInConflict = true, conflict = conflict(false)) }),
        "lock-none" to (null to with { it.copy(cannotConfirm = CannotConfirm("No screen lock", "Without one, this phone can't confirm changes.", null, null)) }),
        "lock-lost" to (null to lost("")),
        "lock-others" to (Place(Where.LOCK) to lost("Remove this phone on another of your devices, then add it again.")),
        "lock-key" to (Place(Where.LOCK) to lost(
            "Set up this phone again with your recovery key and your relay's address, relay.example.", "Set up again",
            Question("Do you have your recovery key?", "You need all 24 words and your relay's address, relay.example. Without them, nothing can bring your identity back."))),
        "lock-over" to (Place(Where.LOCK) to lost(
            "Nothing can bring your identity back without your recovery key and a relay. Bound has to start over, and people have to add you again. " +
                "Files already saved stay. Your relay may keep your IDs and waiting files until the operator removes you.", "Start over")),
        "deleting" to (null to { it.copy(deletion = Deletion.Running) }),
        "not-deleted" to (null to { it.copy(deletion = Deletion.Stopped(listOf(RelayLeft("relay.example", "Offline")))) }),
        "problem" to (null to { it.copy(problem = Problem("Not sent, names too long", "Use shorter names or fewer folders inside each other.")) }),
        "home" to (null to { it }),
        "people-none" to (null to with { it.copy(people = people.copy(all = listOf())) }),
        "history" to (null to { it }),
        "history-none" to (null to with { it.copy(files = listOf()) }),
        "you" to (null to with { it.copy(relay = relay(RelayState.ONLINE).copy(status = "Online")) }),
        "device" to (Place(Where.DEVICE, "01") to { it }),
        "settings" to (Place(Where.SETTINGS) to { it }),
        "delete" to (Place(Where.DELETE_IDENTITY) to with { it.copy(relay = relay(RelayState.ONLINE)) }),
        "replace-key" to (Place(Where.REPLACE_KEY) to { it }),
        "settle" to (Place(Where.SETTLE) to with { it.copy(isInConflict = true, conflict = conflict(true)) }),
        "own-name" to (Place(Where.OWN_NAME) to { it }),
        "rename" to (Place(Where.RENAME_PERSON, "02") to { it }),
        "person-devices" to (Place(Where.PERSON_DEVICES, "02") to { it }),
        "check-people" to (null to with { it.copy(people = people.copy(needsCheck = true)) }),
        "recovered" to (null to { it.copy(recovery = RecoveryStep.Recovered) }),
        "scan" to adding(Purpose.PERSON, AddingStep.Scanning, Entry.SCAN),
        "relay-code" to (null to { it.copy(addingRelay = AddingRelay(true, AddingRelayStep.Code("Not a code from a relay"))) }),
        "relay-use" to (null to { it.copy(addingRelay = AddingRelay(true, AddingRelayStep.Asking("Use relay.example?", "It keeps files until your devices get them. It can't read them."))) }),
        "relay-added" to (null to { it.copy(addingRelay = AddingRelay(true, AddingRelayStep.Added("relay.example", "If you lose all your devices, you need this address and your recovery key."))) }),
        "file-asks" to (Place(Where.FILE, "01".repeat(16)) to { it }),
        "file-moving" to (Place(Where.FILE, "02".repeat(16), true) to { it }),
        "file-waits" to (Place(Where.FILE, "03".repeat(16), true) to { it }),
        "file-failed" to (Place(Where.FILE, "04".repeat(16), true) to { it }),
        "send" to (null to { it.copy(toSend = toSend) }),
        "send-waits" to (null to { it.copy(toSend = toSend.copy(waits = Problem("Not sent, waiting for Anna's devices", "Open Bound near each other, with its latest version on both. Leave this open until then."))) }),
        "many" to (null to { shown -> shown.copy(home = shown.home?.let { home ->
            home.copy(recoveryKeySaved = false, devices = home.devices + device("My Mac", true) + device("The old tablet in the kitchen that nobody has used for years", true).copy(id = byteArrayOf(2), inHardware = false))
        }) }),
    )

    private val found = { shown: Shown -> shown.copy(recovery = RecoveryStep.Found(listOf(FoundDevice(byteArrayOf(1), "My old phone"), FoundDevice(byteArrayOf(2), "The old tablet in the kitchen that nobody has used for years")))) }

    /** Without an identity. */
    private val early: Map<String, Pair<Place?, (Shown) -> Shown>> = mapOf(
        "failed" to (null to { it.copy(stage = Stage.FAILED) }),
        "loading" to (null to { it.copy(stage = Stage.LOADING) }),
        "removed" to (null to { it.copy(stage = Stage.REMOVED) }),
        "setup" to (null to { it }),
        "name" to (Place(Where.NAME_THIS) to { it }),
        "recover" to (Place(Where.RECOVER) to { it }),
        "recover-address" to (Place(Where.FIND_DEVICES) to { it.copy(recovery = RecoveryStep.Asking("Not an address")) }),
        "lost-devices" to (Place(Where.LOST_DEVICES) to found),
    )

    private fun file(id: Int, isSending: Boolean, name: String, other: String, status: String) = ShownFile(
        id = ByteArray(16) { id.toByte() }, isSending = isSending, name = name, other = other, way = (if (isSending) "To " else "From ") + other, status = status, detail = null,
        size = "3.2 MB", moved = null, sent = 1_795_000_000u, thumbnail = null, place = null, isInPhotos = false, isFolder = false, hasFailed = false, asks = false,
        canCancel = false, canRetry = false, canGoNow = false, sendAgainTo = null, needsFolder = false, isOver = true, isCleared = false, person = null,
        hasPreview = false, preview = null,
    )

    private val files = listOf(
        file(1, false, "A long name for a picture of everybody in the garden.jpg", "Anna", "Waiting").copy(asks = true, hasPreview = true, isOver = false, person = id),
        file(2, true, "Video.mp4", "My Mac", "Sending").copy(moved = Moved(0.4, "1.2 MB of 3.2 MB"), canCancel = true, isOver = false),
        file(3, true, "Backup.zip", "The old tablet in the kitchen", "Waiting for Wi-Fi").copy(canGoNow = true, canCancel = true, isOver = false),
        file(4, true, "Report.pdf", "Anna", "Not sent, sending paused").copy(detail = "Open Anna in People.", hasFailed = true, canRetry = true, canCancel = true, isOver = false),
        file(5, true, "Trip", "My Mac", "Delivered").copy(isFolder = true),
    )

    private fun receiver(id: Int, name: String, detail: String, kind: ReceiverKind) = Receiver(byteArrayOf(id.toByte()), name, detail, kind, null, null, null)

    private val toSend = ToSend(
        title = "3 files", detail = "12.4 MB", thumbnail = null, leftOut = null, hasFolder = false, receiver = byteArrayOf(1), onlyOwnDevices = null, waits = null, pick = 1u,
        receivers = listOf(
            receiver(9, "Any of my devices", "Whichever you save it on", ReceiverKind.ANY),
            receiver(1, "My Mac", "Nearby", ReceiverKind.DEVICE),
            receiver(3, "Anna", "Nearby", ReceiverKind.PERSON),
            receiver(4, "Christopher Montgomery-Featherstonehaugh", "", ReceiverKind.PERSON).copy(problem = "Sending paused, needs your approval"),
        ),
    )

    internal val home = Home(
        id = "1234 5678 9012", recoveryKeySaved = true, canChangeDevices = true, canSend = true, isInConflict = false, keyPlace = "", cannotConfirm = null,
        devices = listOf(device("My phone").copy(id = byteArrayOf(7), isThisDevice = true), device("My Mac", true)),
        files = files, menu = Menu(null, listOf()), people = people, conflict = null, relay = null,
    )
}

private val Shown.asBare get() = copy(
    problem = null, asksOwner = null, words = null, adding = null, toSend = null, addingRelay = null, recovery = null, deletion = null, isBusy = false)
private fun Shown.asNew() = asBare.copy(stage = Stage.NEW, home = null)
private fun Shown.asReady() = asBare.copy(stage = Stage.READY, home = Pretend.home)
