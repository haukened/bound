package us.hauken.bound

import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Dated
import us.hauken.bound.engine.Home
import us.hauken.bound.engine.JustAdded
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.ShownPerson
import us.hauken.bound.engine.isUsable

/** Everybody the owner added. */
class PeoplePage(window: Window) : Page(window) {
    private val conflict = ConflictCard(window)
    private val approve = window.card(Row.opening(window, "Sending paused") { window.go(Where.APPROVE_PEOPLE) }.apply { show("Some people need your approval") })
    private val people = Many<ShownPerson>(window.card(), { it.id.toHexString() }) { person ->
        val row = Row.opening(window, person.name, R.drawable.person) { window.go(Where.PERSON, person.id.toHexString()) }
        row to { row.show(it.status, if (it.hasNamesake) "Added ${Dates.shown(it.added)}" else null, it.name) }
    }
    private val isLimited = window.text("This phone has limits, so it can't add people. Use another one.")
    private val add = addButton("Add a person", Kind.MAIN) { window.act(Act.AddPerson) }

    init { add(conflict.root, approve, people.root, isLimited) }

    override fun show(shown: Shown) {
        val home = shown.home ?: return
        val all = home.people.all
        if (all.isEmpty()) showTitle("No people", "Add someone who's with you.") else showTitle("People")
        conflict.show(home)
        approve.isThere = home.people.toApprove != null
        people.root.isThere = all.isNotEmpty()
        people.show(all)
        isLimited.isThere = !home.people.canChange
        add.isThere = home.people.canChange
    }
}

/** A screen about one person. The window leaves it once they're gone. */
abstract class OnePersonPage(window: Window, protected val id: String, title: String = "", subtitle: String? = null) : Page(window, title, subtitle) {
    final override fun show(shown: Shown) {
        val home = shown.home ?: return
        show(shown, home, home.people.all.find { it.id.toHexString() == id } ?: return)
    }

    protected abstract fun show(shown: Shown, home: Home, person: ShownPerson)
}

/** One person, and what can be changed about them. */
class PersonPage(window: Window, id: String) : OnePersonPage(window, id) {
    private var person: ShownPerson? = null
    // Of each pair, one can't be pressed.
    private val paused = Row(window, "") to Row.opening(window, "") { window.go(Where.APPROVE_PEOPLE) }
    private val name = Row(window, "Name") to Row.opening(window, "Name") { window.go(Where.RENAME_PERSON, id) }
    private val newName = Row(window, "") to Row(window, "", valueType = Type.LINK) { window.act(Act.UseNewName(person!!.id)) }
    private val sendsThrough = Row(window, "Sends through")
    private val devices = Row(window, "Devices") to Row.opening(window, "Devices") { window.go(Where.PERSON_DEVICES, id) }
    private val files = Row.opening(window, "Files") { window.go(Where.PERSON_FILES, id) }
    private val pausedCard = window.card(paused.first, paused.second)
    private val send = addButton("Send", Kind.MAIN) {}.also { window.picker.offer(it, { person?.id }) }
    private val remove = addButton("Remove", Kind.REMOVE) { window.removePerson(person!!) }

    init { add(pausedCard, window.card(name.first, name.second, newName.first, newName.second, sendsThrough, devices.first, devices.second, files)) }

    private fun Pair<Row, Row>.show(opens: Boolean, detail: String? = null, value: String? = null, title: String? = null) {
        first.isThere = !opens
        second.isThere = opens
        (if (opens) second else first).show(detail, value, title)
    }

    override fun show(shown: Shown, home: Home, person: ShownPerson) {
        this.person = person
        val canChange = home.people.canChange
        showTitle(person.name, if (person.isNearby) "Nearby" else person.lastContact?.let { "Last contact: ${Dates.contact(it)}" })
        pausedCard.isThere = person.paused != null
        person.paused?.let { paused.show(canChange && person.needsApproval, it.detail, title = it.title) }
        name.show(canChange, value = person.name)
        val now = person.newName
        if (now != null) {
            newName.show(canChange, value = "Use".takeIf { canChange }, title = "Now called $now")
            newName.second.allow(!shown.isBusy)
        } else {
            newName.first.isThere = false
            newName.second.isThere = false
        }
        sendsThrough.show(value = person.sendsThrough)
        devices.show(person.changes.isNotEmpty(), person.news?.let { "${it.text}: ${Dates.contact(it.time)}" }, person.devices)
        val count = home.files.count { it.person.contentEquals(person.id) }
        files.isThere = count > 0
        files.show(value = counted(count))
        send.isThere = person.canSend
        send.allow(!home.isInConflict && !shown.isBusy)
        remove.isThere = canChange
        remove.allow(!shown.isBusy)
    }

    /** Until then, the row says what's new. */
    override fun left() { person?.takeIf { it.news != null }?.let { window.act(Act.SawPerson(it.id)) } }
}

/** What to call somebody, only on the owner's own devices. */
class RenamePersonPage(window: Window, id: String) : OnePersonPage(window, id, "Name", "Only your devices show it.") {
    private var person: ShownPerson? = null
    private var isBusy = false
    private var isFilled = false
    private val name = addField("Name", Typed.NAME, ::allow)
    private val save = addButton("Save", Kind.MAIN) { rename(name.text) }
    private val useTheirs = addButton("") { rename(null) }

    private fun rename(name: String?) {
        window.act(Act.RenamePerson(person!!.id, name))
        window.goBack()
    }

    private fun allow() { save.allow(!isBusy && isUsable(name.text)) }

    override fun restore(kept: Map<String, Any?>) {
        super.restore(kept)
        isFilled = true
    }

    override fun show(shown: Shown, home: Home, person: ShownPerson) {
        if (!isFilled) name.text = person.name
        isFilled = true
        this.person = person
        isBusy = shown.isBusy
        useTheirs.text = "Use ${person.theirName}"
        useTheirs.isThere = person.name != person.theirName
        useTheirs.allow(!isBusy)
        allow()
    }
}

/** What changed about somebody's devices, newest first. */
class PersonDevicesPage(window: Window, id: String) : OnePersonPage(window, id, "Devices") {
    private val changes = Many<Pair<Int, Dated>>(window.card(), { it }) { (_, change) ->
        Row(window, change.text).apply { show(Dates.contact(change.time)) } to {}
    }

    init { add(changes.root) }

    override fun show(shown: Shown, home: Home, person: ShownPerson) {
        showTitle("Devices", person.name)
        changes.show(person.changes.mapIndexed { place, change -> place to change })
    }
}

/** People with when they were added, since several can have the same name, and a way to remove each. */
private class PeopleToRemove(window: Window) {
    private val all = Many<ShownPerson>(window.card(), { it.id.toHexString() }) { person ->
        Row(window, person.name, valueType = Type.PROBLEM) { window.removePerson(person) }.apply { show("Added ${Dates.shown(person.added)}", "Remove") } to {}
    }
    val root = all.root

    fun show(people: List<ShownPerson>) {
        all.show(people)
        root.isThere = people.isNotEmpty()
    }
}

/** Confirms the people that a device had added which is gone or limited now. */
class ApprovePeoplePage(window: Window) : Page(window) {
    private val people = PeopleToRemove(window)
    private val keep = addButton("", Kind.MAIN) { window.act(Act.ApprovePeople) }

    init { add(people.root) }

    override fun show(shown: Shown) {
        val all = shown.home?.people ?: return
        val question = all.toApprove ?: return
        showTitle(question, "The device that added them was removed or limited.")
        val waiting = all.all.filter { it.needsApproval }
        people.show(waiting)
        keep.text = if (waiting.size == 1) "Keep" else "Keep all"
        keep.allow(!shown.isBusy)
    }
}

/** After a recovery, the owner looks through their people before anything goes to them. */
class CheckPeoplePage(window: Window) : Page(window, "Your people", "Remove anyone who shouldn't be here.") {
    private val people = PeopleToRemove(window)
    private val keep = addButton("Keep all", Kind.MAIN) { window.act(Act.KeepPeople) }
    private var before: Int? = null

    init { add(people.root) }

    override fun show(shown: Shown) {
        val all = shown.home?.people?.all ?: return
        val before = before ?: all.size.also { before = it }
        people.show(all)
        keep.text = if (all.size < before) "Continue" else "Keep all"
        keep.allow(!shown.isBusy)
    }

    override fun keep() = mapOf("before" to before)
    override fun restore(kept: Map<String, Any?>) { before = kept["before"] as Int? }
}

/** Says who was added, and asks whether they took the place of somebody with the same name. */
class AddedPersonPage(window: Window, added: JustAdded) : Page(window) {
    private val people = PeopleToRemove(window)
    override val cancel: () -> Unit = { window.act(Act.FinishAddingPerson) }
    private val done = addButton("Done", Kind.MAIN) { cancel() }
    private val send = addButton("Send a file") {}.also { window.picker.offer(it, { added.id }) { window.act(Act.FinishAddingPerson) } }

    init {
        badge(R.drawable.person)
        add(people.root)
    }

    override fun show(shown: Shown) {
        val all = shown.home?.people ?: return
        val added = all.justAdded ?: return
        val others = all.all.filter { person -> added.sameName.any { it.contentEquals(person.id) } }
        showTitle("${added.name} added", if (others.isEmpty()) null else "Did they replace one of these?")
        people.show(others)
        done.text = when (others.size) { 0 -> "Done"; 1 -> "Keep both"; else -> "Keep all" }
        send.isThere = others.isEmpty() && all.all.any { it.canSend && it.id.contentEquals(added.id) }
    }
}
