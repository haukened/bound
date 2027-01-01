package us.hauken.bound

import android.content.Context
import android.os.Build
import android.view.Gravity
import android.widget.PopupMenu
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Shown

class SettingsPage(window: Window) : Page(window, "Settings") {
    private val saves = SwitchRow(window, "Save automatically") { window.act(Act.SaveAutomatically(it)) }
    private val expires = ExpiryRow(window, "Files expire after") { window.act(Act.ExpireAfter(it)) }
    private val notifies = SwitchRow(window, "Notifications") { window.act(Act.Notify(it)) }
    private val isShown = SwitchRow(window, "Show me to people nearby") { window.act(Act.ShowToPeople(it)) }
    private val isHidden = window.text("People can reach you only through your relay.", Type.SECONDARY)
    private val logs = SwitchRow(window, "Debug logging") { window.act(if (it) Act.StartLog(version(true)) else Act.StopLog) }

    init {
        val version = Row(window, "Version").apply { show(value = version(false)) }
        add(
            window.card(saves, expires.row, notifies),
            window.stack(Space.SMALL, window.card(isShown), isHidden),
            window.card(page("Help", "help"), page("Privacy policy", "privacy"), logs, version),
        )
    }

    private fun page(title: String, name: String) = Row(window, title, end = window.icon(R.drawable.out, Tint.SECONDARY, 16)) {
        window.openPage("https://github.com/haukened/bound/blob/main/docs/$name.md")
    }

    override fun show(shown: Shown) {
        val now = shown.choices
        saves.show(now.savesAutomatically, "Only from your own devices")
        expires.show(now.hours)
        notifies.show(now.notifies)
        isShown.show(now.shownToPeople, "On this phone")
        isHidden.isThere = !now.shownToPeople
        logs.show(now.isLogging, if (now.isLogging) "Off after 24 hours" else null)
    }
}

/** As reports need it: "Bound 0.5.0 (90), Android 17". A log also says which phone it is. */
fun version(isLong: Boolean) = "Bound ${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE}), Android ${Build.VERSION.RELEASE}" +
    if (isLong) " (${Build.VERSION.SDK_INT}), ${Build.MANUFACTURER} ${Build.MODEL}, ${Build.SUPPORTED_ABIS.first()}" else ""

/** How long a file may take to arrive. */
class ExpiryRow(context: Context, title: String, private val chosen: (UInt) -> Unit) {
    var hours = 0u
        private set
    val row: Row = Row.opening(context, title) { open() }

    private fun open() {
        PopupMenu(row.context, row, Gravity.END).apply {
            choices.forEachIndexed { place, (hours, name) -> menu.add(0, place, place, name).isChecked = hours == this@ExpiryRow.hours }
            menu.setGroupCheckable(0, true, true)
            setOnMenuItemClickListener { chosen(choices[it.itemId].first); true }
            show()
        }
    }

    fun show(hours: UInt) {
        this.hours = hours
        row.show(value = choices.find { it.first == hours }?.second)
    }

    private companion object {
        val choices = listOf(1u to "1 hour", 24u to "1 day", 7u * 24u to "7 days", 30u * 24u to "30 days")
    }
}
