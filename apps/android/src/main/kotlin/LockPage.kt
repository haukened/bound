package us.hauken.bound

import android.app.admin.DevicePolicyManager
import android.content.Intent
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Home
import us.hauken.bound.engine.Shown

// Changes to the owner's devices need a key that Android only gives out after it has asked who's there. Once there's no
// screen lock anymore, it deletes that key for good.

private const val NO_LOCK = "No screen lock"
private const val WHY_LOCK = "Without one, this phone can't confirm changes."
private val makeLock get() = Intent(DevicePolicyManager.ACTION_SET_NEW_PASSWORD)

/** Without a screen lock, it would only fail at the end. */
fun Window.addDevice() = if (Bound.platform.lock == Lock.NONE) ask(NO_LOCK, WHY_LOCK, "Settings") { open(makeLock) } else act(Act.AddDevice)

/** Says that this phone can't confirm changes, and leads to what helps. */
class LockCard(window: Window) {
    private val none = Row.opening(window, NO_LOCK) { window.open(makeLock) }
    private val lost = Row.opening(window, "This phone can't confirm changes anymore") { window.go(Where.LOCK) }
    val root = window.card(none, lost)

    init {
        none.show(WHY_LOCK)
        lost.show("Its screen lock was removed.")
    }

    fun show() {
        val now = Bound.platform.lock
        none.isThere = now == Lock.NONE
        lost.isThere = now == Lock.LOST
        root.isThere = now != Lock.FINE
    }
}

/** What's left to do once the key is gone. */
class LockPage(window: Window) :
    Page(window, "This phone can't confirm changes anymore", "Its screen lock was removed, and Android then deleted the key for that.") {
    private val help = window.text("")
    private val again = addButton("", Kind.REMOVE, ::startAgain)
    private var home: Home? = null

    init { add(help) }

    private val Home.hasOthers get() = devices.any { !it.isThisDevice }
    /** The relay has the list of devices, and the key opens it. */
    private val Home.canComeBack get() = recoveryKeySaved && relay != null

    override fun show(shown: Shown) {
        val now = shown.home ?: return
        home = now
        help.show(when {
            now.hasOthers -> "Remove this phone on another of your devices, then add it again."
            now.canComeBack -> "Set up this phone again with your recovery key and your relay's address, ${now.relay!!.address}."
            else -> "This is your only device, and without your recovery key and a relay nothing can bring it back. Bound has to start over, and people have to add you again. Files already saved stay."
        })
        again.isThere = !now.hasOthers
        again.text = if (now.canComeBack) "Set up again" else "Start over"
        again.allow(!shown.isBusy)
    }

    private fun startAgain() {
        val canComeBack = home?.canComeBack == true
        window.ask(if (canComeBack) "Set up this phone again?" else "Start over?",
            if (canComeBack) "You need your recovery key for that. Have it ready." else "Your keys, people, history and settings are deleted.",
            again.text.toString()) { window.act(Act.StartAgain) }
    }
}
