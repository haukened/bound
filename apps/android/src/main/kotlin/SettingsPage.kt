package us.hauken.bound

import android.content.Context
import android.content.Intent
import android.os.Build
import android.provider.Settings
import android.view.Gravity
import android.view.View
import android.widget.PopupMenu
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Cellular
import us.hauken.bound.engine.Shown

class SettingsPage(window: Window) : Page(window, "Settings") {
    private val saves = SwitchRow(window, "Save automatically") { window.act(Act.SaveAutomatically(it)) }
    private val expires = MenuRow.expiry(window, "Files expire after") { window.act(Act.ExpireAfter(it)) }
    private val cellular = MenuRow.cellular(window) { window.act(Act.UseCellular(it)) }
    private val notifies = SwitchRow(window, "Notifications") {
        window.act(Act.Notify(it))
        if (it) window.allowNotices()
    }
    private val receives: SwitchRow = SwitchRow(window, "Receive while closed") { receive(it) }
    private val isShown = SwitchRow(window, "Show me to people nearby") { window.act(Act.ShowToPeople(it)) }
    private val isHidden = window.text("People can reach you only through your relay.", Type.SECONDARY)
    private val shareLog = Row.opening(window, "Share log") { window.go(Where.DEBUG_LOG) }
    private val logs = SwitchRow(window, "Debug logging") { window.act(if (it) Act.StartLog(version(true)) else Act.StopLog) }

    init {
        val version = Row(window, "Version").apply { show(value = version(false)) }
        val licenses = Row.opening(window, "Licenses") { window.go(Where.LICENSES) }
        // It's better known before than after.
        val lock = Row(window, "Screen lock", end = window.icon(R.drawable.out, Tint.SECONDARY, 16)) { window.open(Intent(Settings.ACTION_SECURITY_SETTINGS)) }
        lock.show("If you remove it, this phone can't confirm changes anymore.")
        add(
            window.card(saves, expires.root, cellular.root, notifies, receives),
            window.stack(Space.SMALL, window.card(isShown), isHidden),
            window.card(lock),
            window.card(page("Help", "help"), page("Privacy policy", "privacy"), licenses, logs, shareLog, version),
            window.card(Row.opening(window, "Delete my identity", titleType = Type.STRONG_PROBLEM) { window.go(Where.DELETE_IDENTITY) }),
        )
    }

    private fun receive(isOn: Boolean) {
        Bound.platform.receivesWhileClosed = isOn
        showReceives()
    }

    private fun showReceives() = receives.show(Bound.platform.receivesWhileClosed, "Android shows a notification the whole time")

    private fun page(title: String, name: String) = Row(window, title, end = window.icon(R.drawable.out, Tint.SECONDARY, 16)) {
        window.openPage("https://github.com/haukened/bound/blob/main/docs/$name.md")
    }

    override fun show(shown: Shown) {
        val now = shown.choices
        saves.show(now.savesAutomatically, "Only from your own devices")
        expires.show(now.hours)
        cellular.show(now.cellular, when (now.cellular) {
            Cellular.ANY_SIZE -> null
            Cellular.OFF -> "Files wait for Wi-Fi"
            else -> "Larger files wait for Wi-Fi"
        })
        notifies.show(now.notifies && window.mayNotify, if (now.notifies && !window.mayNotify) "Turned off in Android's settings" else null)
        showReceives()
        isShown.show(now.shownToPeople, "On this phone")
        isHidden.isThere = !now.shownToPeople
        shareLog.isThere = now.log != null
        logs.show(now.isLogging, if (now.isLogging) "Off after 24 hours" else null)
    }
}

/** As reports need it: "Bound 0.5.0 (90), Android 17". A log also says which phone it is. */
fun version(isLong: Boolean) = "Bound ${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE}), Android ${Build.VERSION.RELEASE}" +
    if (isLong) " (${Build.VERSION.SDK_INT}), ${Build.MANUFACTURER} ${Build.MODEL}, ${Build.SUPPORTED_ABIS.first()}" else ""

/** A row that opens a menu of what it can be. */
class MenuRow<T>(context: Context, title: String, private val choices: List<Pair<T, String>>, private val wanted: (T) -> Unit) {
    var chosen: T? = null
        private set
    val root: Row = Row.opening(context, title) { open() }

    private fun open() = root.menu(choices.map { it.second }, choices.indexOfFirst { it.first == chosen }) { wanted(choices[it].first) }

    fun show(chosen: T?, detail: String? = null) {
        this.chosen = chosen
        root.show(detail, choices.find { it.first == chosen }?.second)
    }

    companion object {
        /** How long a file may take to arrive. */
        fun expiry(context: Context, title: String, wanted: (UInt) -> Unit) =
            MenuRow(context, title, listOf(1u to "1 hour", 24u to "1 day", 7u * 24u to "7 days", 30u * 24u to "30 days"), wanted)

        fun cellular(context: Context, wanted: (Cellular) -> Unit) = MenuRow(context, "Cellular use", listOf(
            Cellular.OFF to "Off", Cellular.UP_TO50_MB to "Up to 50 MB", Cellular.UP_TO200_MB to "Up to 200 MB",
            Cellular.UP_TO1_GB to "Up to 1 GB", Cellular.ANY_SIZE to "Any size",
        ), wanted)
    }
}

/** A menu that belongs to a row or button. [marked] has the mark of what's chosen now. */
fun View.menu(titles: List<String>, marked: Int? = null, chosen: (Int) -> Unit) = PopupMenu(context, this, Gravity.END).run {
    titles.forEachIndexed { place, title -> menu.add(0, place, place, title).isChecked = place == marked }
    if (marked != null) menu.setGroupCheckable(0, true, true)
    setOnMenuItemClickListener { chosen(it.itemId); true }
    show()
}
