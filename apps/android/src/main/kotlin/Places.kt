package us.hauken.bound

import us.hauken.bound.engine.RecoveryStep
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.Stage

enum class Tab(val title: String, val icon: Int) {
    HOME("Home", R.drawable.home), PEOPLE("People", R.drawable.people), HISTORY("History", R.drawable.history), YOU("You", R.drawable.person)
}

enum class Where {
    NAME_THIS, JOIN, CHECK_WORDS, RECOVER, FIND_DEVICES, LOST_DEVICES,
    FILE, DEVICE, SETTINGS, REPLACE_KEY, RELAY, OWN_NAME, PERSON, RENAME_PERSON, PERSON_DEVICES, PERSON_FILES, APPROVE_PEOPLE,
    CONFLICT, SETTLE, LOCK, DELETE_IDENTITY, LICENSES, DEBUG_LOG,
}

/** Where the owner went from a tab, or during setup. Whatever the engine has to say comes before that. */
data class Place(val where: Where, val id: String = "", val flag: Boolean = false) {
    override fun toString() = "$where|$id|$flag"

    companion object {
        fun of(text: String) = text.split("|").let { (where, id, flag) -> Place(Where.valueOf(where), id, flag.toBoolean()) }
    }
}

/** Where the owner is. It outlives the window, which Android makes again when the theme or the text size changes. */
class Path {
    var tab = Tab.HOME
    private val tabs = Tab.entries.associateWith { mutableListOf<Place>() }
    private val setup = mutableListOf<Place>()
    private var isSettingUp = false

    /** The recovery words, on the way to the relay's address, and the new name, on the way to the lost devices. */
    var words = ""
    var name = ""

    /** What the owner picks outlives the window too. */
    val picker = Picker()

    /** What was typed or chosen on the last screen, and which one that was. */
    var kept: Pair<Any, Map<String, Any?>>? = null

    val places get() = if (isSettingUp) setup else tabs.getValue(tab)
    val last get() = places.lastOrNull()

    /** Follows what the engine shows, and leaves screens about things that aren't there anymore. */
    fun follow(before: Shown?, now: Shown?) {
        if (before != null && before.stage != Stage.LOADING && before.stage != now?.stage) clear()
        isSettingUp = now?.stage != Stage.READY
        for (path in tabs.values + listOf(setup)) path.removeAll { isGone(it, now) }
    }

    fun clear() {
        tab = Tab.HOME
        for (path in tabs.values + listOf(setup)) path.clear()
        words = ""
        name = ""
    }

    private fun isGone(place: Place, shown: Shown?): Boolean {
        if (shown == null || shown.stage == Stage.LOADING) return false
        val home = shown.home
        fun hasPerson() = home?.people?.all?.any { it.id.toHexString() == place.id } == true
        return when (place.where) {
            // The words come and go by themselves.
            Where.CHECK_WORDS -> shown.words == null
            Where.REPLACE_KEY -> shown.words != null
            Where.LOST_DEVICES -> shown.recovery !is RecoveryStep.Found
            Where.RELAY -> home?.relay == null
            Where.FILE -> home?.files?.any { it.isSending == place.flag && it.id.toHexString() == place.id } != true
            Where.DEVICE -> home?.devices?.any { it.id.toHexString() == place.id } != true
            Where.PERSON, Where.RENAME_PERSON, Where.PERSON_DEVICES, Where.PERSON_FILES -> !hasPerson()
            Where.APPROVE_PEOPLE -> home?.people?.toApprove == null
            Where.CONFLICT, Where.SETTLE -> home?.conflict == null
            Where.LOCK -> home?.cannotConfirm?.wayOn == null
            Where.DEBUG_LOG -> shown.choices.log == null
            else -> false
        }
    }

    /** Only where the owner was. Setup isn't in it, as it goes on from words that never leave the memory. */
    fun save() = arrayListOf(tab.name).apply { tabs.getValue(tab).filter { it.where != Where.CHECK_WORDS }.forEach { add(it.toString()) } }

    fun restore(saved: List<String>) {
        tab = Tab.valueOf(saved[0])
        tabs.getValue(tab).addAll(saved.drop(1).map(Place::of))
    }
}
