package us.hauken.bound

import java.text.NumberFormat
import java.time.Instant
import java.time.LocalDate
import java.time.LocalDateTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Home
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.ShownDevice
import us.hauken.bound.engine.isUsable

/** Days as the owner reads them. */
object Dates {
    /** Other devices choose some times, so they can be anything. */
    private fun of(time: ULong): LocalDateTime =
        LocalDateTime.ofInstant(Instant.ofEpochSecond(time.coerceAtMost(253_402_214_400u).toLong()), ZoneId.systemDefault())

    fun day(time: ULong): LocalDate = of(time).toLocalDate()

    fun shown(day: LocalDate): String = day.format(DateTimeFormatter.ofPattern("MMM d, yyyy"))

    fun shown(time: ULong) = shown(day(time))

    /** "Today", or the date. */
    fun contact(time: ULong) = if (day(time) == LocalDate.now()) "Today" else shown(time)

    /** The time if it's today, otherwise the day too. */
    fun moment(time: ULong): String = of(time).format(DateTimeFormatter.ofPattern(if (day(time) == LocalDate.now()) "h:mm a" else "MMM d, h:mm a"))

    fun name(day: LocalDate) = when (day) {
        LocalDate.now() -> "Today"
        LocalDate.now().minusDays(1) -> "Yesterday"
        else -> shown(day)
    }
}

fun counted(count: Int): String = NumberFormat.getIntegerInstance().format(count)

/** A row for each device, which opens its screen. */
class DeviceList(private val window: Window) {
    private val rows = Many<ShownDevice>(window.card(), { it.id.toHexString() + it.name }) { device ->
        // Bound doesn't know what kind of device it is.
        val row = if (device.isThisDevice) Row(window, "This phone", R.drawable.phone)
        else Row.opening(window, device.name, R.drawable.devices) { window.go(Where.DEVICE, device.id.toHexString()) }
        row to { row.show(if (it.isOutdated) "Not updated" else if (it.inHardware) null else "Software keys", "Nearby".takeIf { _ -> it.isNearby }) }
    }
    /** Without it, no device can be found. */
    private val network = Row(window, "\"${window.localNetworkName}\" is off", valueType = Type.LINK) { window.openSettings() }
    private val networkCard = window.card(network)
    val root = window.stack(Space.SMALL, rows.root, networkCard)

    init { network.show("Bound can't find your devices.", "Settings") }

    fun show(devices: List<ShownDevice>) {
        rows.show(devices)
        networkCard.isThere = !window.hasLocalNetwork && devices.any { !it.isThisDevice }
    }
}

/** Opens the words until they're saved. Afterwards, it replaces them. */
class KeyCard(window: Window) {
    private var isSaved = false
    private val row = Row.opening(window, "Recovery key") { if (isSaved) window.go(Where.REPLACE_KEY) else window.act(Act.ShowWords) }
    val root = window.card(row)

    fun show(home: Home) {
        isSaved = home.recoveryKeySaved
        row.show(value = "Saved".takeIf { isSaved }, title = if (isSaved) "Recovery key" else "Recovery key not saved")
    }
}

/** This phone, the owner's other devices, and everything that's set once. */
class YouPage(window: Window) : Page(window, "You") {
    private val lock = LockCard(window)
    private val conflict = ConflictCard(window)
    private val devices = DeviceList(window)
    private val key = KeyCard(window)
    private val relay = RelayCard(window)
    private val ownName = Row(window, "Your name")
    private val changeOwnName = Row.opening(window, "Your name") { window.go(Where.OWN_NAME) }
    private val add = addButton("Add a device", Kind.MAIN) { window.addDevice() }

    init {
        add(
            lock.root, conflict.root,
            window.card(ownName, changeOwnName),
            window.group("Devices", window.stack(Space.SMALL, devices.root, key.root, relay.root, window.card(Row.opening(window, "Settings") { window.go(Where.SETTINGS) }))),
        )
    }

    override fun show(shown: Shown) {
        val home = shown.home ?: return
        lock.show()
        conflict.show(home)
        devices.show(home.devices)
        key.show(home)
        relay.show(home)
        ownName.isThere = !home.people.canChange
        ownName.show(value = home.people.ownName)
        changeOwnName.isThere = home.people.canChange
        changeOwnName.show(value = home.people.ownName)
        add.isThere = home.canChangeDevices && Bound.platform.lock != Lock.LOST
    }
}

/** One of the owner's other devices. */
class DevicePage(window: Window, private val id: String) : Page(window) {
    private val contact = Row(window, "Last contact")
    private val added = Row(window, "Added")
    private val software = Row(window, "Software keys")
    private val sends = SwitchRow(window, "Can send") { limit(device!!.copy(sends = it)) }
    private val receives = SwitchRow(window, "Can receive") { limit(device!!.copy(receives = it)) }
    private val usesRelay = SwitchRow(window, "Can use a relay") { limit(device!!.copy(usesRelay = it)) }
    private val isLimited = window.text("This phone has limits, so it can't change your devices. Use another one.")
    private val send = addButton("Send", Kind.MAIN) {}.also { window.picker.offer(it, { device?.id }) }
    private val remove = addButton("Remove", Kind.REMOVE) { window.removeDevice(device!!) }
    private var device: ShownDevice? = null

    init { add(window.card(contact, added, software), window.card(sends, receives, usesRelay), isLimited) }

    private fun limit(wanted: ShownDevice) = window.act(Act.Limit(wanted.id, wanted.sends, wanted.receives, wanted.usesRelay))

    override fun show(shown: Shown) {
        val home = shown.home ?: return
        val now = home.devices.find { it.id.toHexString() == id } ?: return
        device = now
        showTitle(now.name)
        contact.isThere = now.isNearby || now.lastContact != null
        contact.show(value = if (now.isNearby) "Nearby" else now.lastContact?.let { Dates.contact(it) })
        added.show(value = Dates.shown(now.added))
        software.isThere = !now.inHardware
        val canChange = home.canChangeDevices && !shown.isBusy
        sends.show(now.sends, canChange = canChange)
        receives.show(now.receives, canChange = canChange)
        usesRelay.show(now.usesRelay, if (now.usesRelay) null else "Only sends and receives nearby", canChange)
        isLimited.isThere = !home.canChangeDevices
        send.isThere = home.canSend && now.receives
        send.allow(!home.isInConflict && !shown.isBusy)
        remove.isThere = home.canChangeDevices
        remove.allow(canChange)
    }
}

/** What other people call the owner. Comes before the first person is added, and is in "You". */
class OwnNamePage(window: Window, isFirst: Boolean) : Page(window, "Your name", "People see it when you add each other.") {
    private var isBusy = false
    private var isFilled = false
    private val name = addField("Name", Typed.NAME, ::allow)
    private val save = addButton(if (isFirst) "Continue" else "Save", Kind.MAIN) {
        window.act(Act.SetOwnName(name.text))
        if (!isFirst) window.goBack()
    }
    override val cancel: (() -> Unit)? = if (isFirst) ({ window.act(Act.StopAskingOwnName) }) else null

    init { if (isFirst) addButton("Cancel") { cancel!!() } }

    override fun restore(kept: Map<String, Any?>) {
        super.restore(kept)
        isFilled = true
    }

    override fun show(shown: Shown) {
        if (!isFilled) name.text = shown.home?.people?.ownName ?: ""
        isFilled = true
        isBusy = shown.isBusy
        allow()
    }

    private fun allow() { save.allow(!isBusy && isUsable(name.text)) }
}
