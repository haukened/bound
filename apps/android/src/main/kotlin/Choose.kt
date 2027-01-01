package us.hauken.bound

import us.hauken.bound.engine.Act
import us.hauken.bound.engine.AddingRelayStep
import us.hauken.bound.engine.AddingStep
import us.hauken.bound.engine.Deletion
import us.hauken.bound.engine.Entry
import us.hauken.bound.engine.RecoveryStep
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.Stage

/** Which screen it is now, and how to make it. What tells it from others comes first. */
fun choose(window: Window, shown: Shown?, places: List<Place>, tab: Tab = window.path.tab): Pair<Any, () -> Page> {
    val home = shown?.home
    return when {
        Bound.hasFailed || shown?.stage == Stage.FAILED -> "failed" to { FailedPage(window) }
        shown == null || shown.stage == Stage.LOADING -> "loading" to { LoadingPage(window) }
        shown.stage == Stage.REMOVED -> "removed" to { RemovedPage(window) }
        shown.adding != null -> chooseAdding(window, shown.adding!!)
        shown.words != null -> shown.words!!.let { words ->
            val place = places.lastOrNull()
            if (place?.where == Where.CHECK_WORDS) place to { CheckWordsPage(window, words) } else "words" to { WordsPage(window, words, home?.id ?: "") }
        }
        shown.stage == Stage.NEW -> chooseSetup(window, shown.recovery, places.lastOrNull())
        window.picker.isPreparing -> "preparing" to { PreparingPage(window) }
        shown.toSend?.waits != null -> shown.toSend!!.waits!!.let { it to { WaitsPage(window, it) } }
        shown.toSend != null -> "send" to { SendPage(window, shown.toSend!!, shown.choices.hours) }
        else -> places.lastOrNull()?.let { it to { make(window, it) } } ?: when (tab) {
            Tab.HOME -> tab to { HomePage(window) }
            Tab.PEOPLE -> tab to { PeoplePage(window) }
            Tab.HISTORY -> tab to { HistoryPage(window) }
            Tab.YOU -> tab to { YouPage(window) }
        }
    }
}

/** The same before there's an identity. */
private fun chooseSetup(window: Window, recovery: RecoveryStep?, place: Place?): Pair<Any, () -> Page> = when (place?.where) {
    Where.NAME_THIS -> place to { NamePage(window) { window.act(Act.SetUp(it)) } }
    Where.JOIN -> place to { NamePage(window) { window.act(Act.Join(it)) } }
    else -> "setup" to { SetupPage(window) }
}

private fun make(window: Window, place: Place): Page = when (place.where) {
    Where.FILE -> FilePage(window, place.id, place.flag)
    Where.DEVICE -> DevicePage(window, place.id)
    Where.SETTINGS -> SettingsPage(window)
    Where.REPLACE_KEY -> ReplaceKeyPage(window)
    Where.OWN_NAME -> OwnNamePage(window, false)
    else -> HomePage(window)
}
