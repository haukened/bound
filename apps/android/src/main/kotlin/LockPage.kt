package us.hauken.bound

import android.app.AlertDialog
import android.app.admin.DevicePolicyManager
import android.content.Intent
import us.hauken.bound.engine.Home
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.ShownButton

// Changes to the owner's devices need a key that Android only gives out after it has asked who's there. Once there's no
// screen lock anymore, it deletes that key for good. The engine knows, and says what's left to do.

/** Says that this phone can't confirm changes, and leads to what helps. */
class LockCard(window: Window) {
    private var hasWayOn = false
    private val row = Row.opening(window, "") {
        // Without a way on, it's only Android's screen lock that's missing.
        if (hasWayOn) window.go(Where.LOCK) else window.open(Intent(DevicePolicyManager.ACTION_SET_NEW_PASSWORD))
    }
    val root = window.card(row)

    fun show(home: Home) {
        val now = home.cannotConfirm
        root.isThere = now != null
        hasWayOn = now?.wayOn != null
        if (now != null) row.show(now.detail, title = now.title)
    }
}

/** What's left to do once the key is gone. That can change while it's open, once the relay has answered. */
class LockPage(window: Window) : Page(window) {
    private val help = window.text(null)
    private var now: ShownButton? = null
    private val again = addButton("", Kind.REMOVE, ::startAgain)
    /** The question about this button, if it was asked. */
    private var asked: Pair<ShownButton, AlertDialog?>? = null

    init { add(help) }

    override fun show(shown: Shown) {
        val why = shown.home?.cannotConfirm ?: return
        now = why.button
        showTitle(why.title, why.detail)
        help.show(why.wayOn)
        again.isThere = now != null
        again.text = now?.label
        again.allow(!shown.isBusy)
        if (asked?.first != now) left()
    }

    override fun left() {
        asked?.second?.dismiss()
        asked = null
    }

    private fun startAgain() {
        val button = now ?: return
        val question = button.asks ?: return window.act(button.act)
        asked = button to window.ask(question.title, question.text, button.label) { window.act(button.act) }
    }
}
