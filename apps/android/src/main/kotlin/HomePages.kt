package us.hauken.bound

import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Shown

/** What goes on now: the devices, and the latest files. */
class HomePage(window: Window) : Page(window) {
    private val devices = DeviceList(window)
    private val devicesTitle = window.text("Devices", Type.GROUP)
    private val devicesGroup = window.stack(Space.SMALL, devicesTitle, devices.root)
    private val key = KeyCard(window)
    private val add = addButton("Add a device", Kind.MAIN) { window.act(Act.AddDevice) }

    init { add(devicesGroup, key.root) }

    override fun show(shown: Shown) {
        val home = shown.home ?: return
        val others = home.devices.filter { !it.isThisDevice }
        val nearby = others.filter { it.isNearby }
        showTitle(if (others.isEmpty() && !home.canSend) "No devices" else "Home")
        devicesGroup.isThere = others.isNotEmpty()
        devicesTitle.show(if (nearby.isEmpty()) "Devices" else "Nearby")
        devices.show(nearby.ifEmpty { others })
        key.root.isThere = !home.recoveryKeySaved
        key.show(home)
        add.isThere = others.isEmpty() && !home.canSend && home.canChangeDevices
    }
}

class PeoplePage(window: Window) : Page(window, "No people", "Add someone who's with you.")

class HistoryPage(window: Window) : Page(window, "No files")
