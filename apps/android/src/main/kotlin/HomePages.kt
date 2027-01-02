package us.hauken.bound

import java.time.LocalDate
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.ShownFile

/** What goes on now: files that wait for an answer, the devices, and the latest files. */
class HomePage(window: Window) : Page(window) {
    private val lock = LockCard(window)
    private val conflict = ConflictCard(window)
    private val forgotten = ForgottenCard(window)
    private val waiting = Many<ShownFile>(window.stack(Space.SMALL), { it.key }) { file -> WaitingFile(window, file).let { it.root to it::show } }
    private val waitingGroup = window.group("Waiting", waiting.root)
    private val devices = DeviceList(window)
    private val devicesTitle = window.text("Devices", Type.GROUP)
    private val devicesGroup = window.stack(Space.SMALL, devicesTitle, devices.root)
    private val recent = FileRow.many(window)
    private val clear = window.iconButton(R.drawable.sweep, "Clear", Tint.LINK) { window.act(Act.Clear) }
    private val recentGroup = window.group("Recent", clear, recent.root)
    private val key = KeyCard(window)
    private val send = addButton("Send", Kind.MAIN) {}.also { window.picker.offer(it) }
    private val add = addButton("Add a device", Kind.MAIN) { window.act(Act.AddDevice) }

    init { add(lock.root, conflict.root, forgotten.root, waitingGroup, devicesGroup, recentGroup, key.root) }

    override fun show(shown: Shown) {
        val home = shown.home ?: return
        val others = home.devices.filter { !it.isThisDevice }
        val nearby = others.filter { it.isNearby }
        showTitle(if (others.isEmpty() && !home.canSend) "No devices" else "Home")
        lock.show(home)
        conflict.show(home)
        forgotten.show(home)
        val (asking, rest) = home.files.partition { it.asks }
        waitingGroup.isThere = asking.isNotEmpty()
        waiting.show(asking)
        devicesGroup.isThere = others.isNotEmpty()
        devicesTitle.show(if (nearby.isEmpty()) "Devices" else "Nearby")
        devices.show(nearby.ifEmpty { others })
        val latest = rest.filter { !it.isCleared }.take(5)
        recentGroup.isThere = latest.isNotEmpty()
        recent.show(latest)
        clear.isThere = latest.any { it.isOver }
        key.root.isThere = !home.recoveryKeySaved
        key.show(home)
        send.isThere = home.canSend
        send.allow(!home.isInConflict && !shown.isBusy)
        add.isThere = others.isEmpty() && !home.canSend && home.canChangeDevices && home.cannotConfirm == null
    }
}

/** Every file, or those to and from one person, grouped by day, the latest first. */
class HistoryPage(window: Window, private val person: String? = null) : Page(window) {
    private val days = Many<Pair<LocalDate, List<ShownFile>>>(window.stack(Space.GROUP), { it.first }) { (day, _) ->
        val files = FileRow.many(window)
        window.group(Dates.name(day), files.root) to { files.show(it.second) }
    }
    private var all = listOf<ShownFile>()
    /** Each row costs memory, so there are more only once the owner gets near the last of them. */
    private var most = STEP

    init { add(days.root) }

    override fun show(shown: Shown) {
        val home = shown.home ?: return
        all = if (person == null) home.files else home.files.filter { it.person?.toHexString() == person }
        if (person == null) showTitle(if (all.isEmpty()) "No files" else "History")
        else showTitle("Files", home.people.all.find { it.id.toHexString() == person }?.name)
        draw()
    }

    private fun draw() = days.show(all.sortedByDescending { it.sent }.take(most).groupBy { Dates.day(it.sent) }.toList())

    override fun nearsEnd() {
        if (most >= all.size) return
        most += STEP
        draw()
    }

    private companion object { const val STEP = 40 }
}
