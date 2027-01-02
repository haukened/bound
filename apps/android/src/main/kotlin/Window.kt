package us.hauken.bound

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager.LayoutParams.FLAG_SECURE
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams
import android.widget.ProgressBar
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.AddingRelayStep
import us.hauken.bound.engine.AddingStep
import us.hauken.bound.engine.AsksOwner
import us.hauken.bound.engine.Presence
import us.hauken.bound.engine.Problem
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.ShownDevice
import us.hauken.bound.engine.ShownPerson
import us.hauken.bound.engine.Sight
import us.hauken.bound.engine.Stage

/** The only window. It shows what the engine says, and tells it what the owner wants. */
class Window : Activity() {
    lateinit var path: Path
        private set
    private lateinit var root: FrameLayout
    private lateinit var all: LinearLayout
    private lateinit var side: LinearLayout
    private lateinit var bar: LinearLayout
    private lateinit var content: FrameLayout
    private lateinit var tabs: TabBar
    private lateinit var busy: ProgressBar
    /** TalkBack says what this is set to. */
    private lateinit var voice: View
    private lateinit var goingBack: GoingBack

    private var page: Page? = null
    /** Tells the screen from others. It changes only if this does. */
    private var key: Any? = null
    /** The screen below, while the owner swipes back. */
    private var below: Pair<Any, Page>? = null
    private var question: AlertDialog? = null
    private var seen: Problem? = null
    private var hadContrast = false
    private var isTyping = false
    private var before: Shown? = null
    /** Bound itself opened something else on top, so the owner is still busy with it. */
    private var isLeaving = false
    var isAskingForCamera = false
        private set

    val shown get() = Bound.shown
    val picker get() = path.picker

    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)
        readTry(this, intent)
        hadContrast = wantsContrast()
        @Suppress("DEPRECATION")
        path = lastNonConfigurationInstance as Path? ?: Path().apply { saved?.getStringArrayList("path")?.let { restore(it) } }
        // Nothing else hears what's on the screen: no service that fills in forms, and none that learns from it. Android
        // tells the first of each window as a whole, so it's not enough to leave out the fields.
        window.decorView.importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
        window.decorView.importantForContentCapture = View.IMPORTANT_FOR_CONTENT_CAPTURE_NO_EXCLUDE_DESCENDANTS
        // No other app draws over Bound while it's on screen.
        window.setHideOverlayWindows(true)
        make()
        goingBack = GoingBack(this)
        Bound.watcher = ::look
        Bound.start()
        picker.window = this
        if (saved == null) takeSafely(intent)
        if (Bound.shown != null) look() else render()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        takeSafely(intent)
        if (page != null) render()
    }

    /** What another app put in there may be something else than what it should be, and Android finds out only when it's read. */
    private fun takeSafely(intent: Intent) = try { take(intent) } catch (error: RuntimeException) { Bound.note("Nothing to take", error) }

    /** Another app shared something, or the owner tapped a notification. */
    private fun take(intent: Intent) {
        // Android brings the same again when Bound is opened from the list of recent apps.
        if (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return
        picker.takeShared(intent)
        intent.getStringExtra(FILE)?.let { openFile(it, intent.getBooleanExtra(IS_SENDING, false)) }
        this.intent = Intent()
    }

    private fun openFile(id: String, isSending: Boolean) {
        path.tab = Tab.HOME
        path.places.apply { clear(); add(Place(Where.FILE, id, isSending)) }
    }

    override fun onActivityResult(request: Int, result: Int, intent: Intent?) {
        super.onActivityResult(request, result, intent)
        if (result == RESULT_OK && intent != null) picker.takePicked(request, intent)
    }

    override fun onStart() {
        super.onStart()
        isLeaving = false
        isOpen = true
        // The owner may come back from Android's settings.
        if (wantsContrast() != hadContrast) return recreate()
        Bound.act(Act.Woke)
        Bound.aside { Push.look() }
        if (page != null) render()
    }

    override fun onResume() {
        super.onResume()
        Bound.act(Act.See(Sight.IN_FRONT))
        Notices.forgetWaiting(this)
    }

    override fun onPause() {
        Bound.act(Act.See(Sight.OPEN))
        // Later, Android wouldn't allow it.
        if (shown != null && Carry.isMoving) Carry.begin(this)
        super.onPause()
    }

    override fun onStop() {
        isOpen = false
        // Adding goes on while Android asks for something. Otherwise the engine has to look again once the owner is back,
        // because they may have changed the screen lock.
        if (!isChangingConfigurations && !(isLeaving && shown?.adding != null)) Bound.act(Act.See(Sight.CLOSED))
        super.onStop()
    }

    override fun onDestroy() {
        if (Bound.watcher == ::look) Bound.watcher = null
        question?.dismiss()
        super.onDestroy()
    }

    @Suppress("OVERRIDE_DEPRECATION")
    override fun onRetainNonConfigurationInstance(): Any {
        path.kept = page?.let { key!! to it.keep() }
        return path
    }

    override fun onSaveInstanceState(saved: Bundle) {
        super.onSaveInstanceState(saved)
        if (shown?.stage == Stage.READY) saved.putStringArrayList("path", path.save())
    }

    override fun onConfigurationChanged(now: Configuration) {
        super.onConfigurationChanged(now)
        layOut()
    }

    // What's always there

    private fun make() {
        window.setDecorFitsSystemWindows(false)
        content = FrameLayout(this)
        bar = stack(0, iconButton(R.drawable.back, "Back") { goBack() }, isLine = true).apply { pad(Space.SMALL, 0) }
        side = stack(0, bar)
        side.addView(content, LayoutParams(FILL, 0, 1f))
        tabs = TabBar(this) { tab ->
            // The tab that's open goes back to its start.
            if (path.tab == tab) path.places.clear()
            path.tab = tab
            render()
        }
        all = LinearLayout(this)
        busy = ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal).apply {
            isIndeterminate = true
            indeterminateTintList = ColorStateList.valueOf(color(Tint.LINK))
            contentDescription = "Busy"
        }
        voice = View(this).apply { accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE }
        root = FrameLayout(this)
        root.addView(all)
        root.addView(busy, FrameLayout.LayoutParams(FILL, dp(4), Gravity.TOP))
        root.addView(voice, FrameLayout.LayoutParams(1, 1))
        root.setOnApplyWindowInsetsListener { _, insets ->
            apply(insets)
            WindowInsets.CONSUMED
        }
        content.addOnLayoutChangeListener { _, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom ->
            if (right - left != oldRight - oldLeft || bottom - top != oldBottom - oldTop) content.post { page?.arrange(content.width, content.height) }
        }
        layOut()
        setContentView(root)
    }

    /** The tabs are below, or at the side where there's little height or much width. */
    private fun layOut() {
        val now = resources.configuration
        val isWide = now.screenWidthDp >= 600 || now.screenHeightDp < 480
        if (all.childCount > 0 && tabs.isAtSide == isWide) return
        all.removeAllViews()
        all.orientation = if (isWide) LinearLayout.HORIZONTAL else LinearLayout.VERTICAL
        tabs.layOut(isWide)
        val rest = if (isWide) LayoutParams(0, FILL, 1f) else LayoutParams(FILL, 0, 1f)
        all.addView(side, rest)
        all.addView(tabs, if (isWide) 0 else 1, if (isWide) LayoutParams(WRAP, FILL) else LayoutParams(FILL, WRAP))
        root.requestApplyInsets()
    }

    private fun apply(insets: WindowInsets) {
        val bars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
        val keyboard = insets.getInsets(WindowInsets.Type.ime()).bottom
        isTyping = keyboard > 0
        root.setPadding(bars.left, bars.top, bars.right, 0)
        showTabs()
        val hasTabsBelow = tabs.isThere && !tabs.isAtSide
        tabs.setPadding(0, 0, 0, bars.bottom)
        side.setPadding(0, 0, 0, if (isTyping) keyboard else if (hasTabsBelow) 0 else bars.bottom)
    }

    private fun showTabs() { tabs.isThere = key is Tab || key is Place && shown?.stage == Stage.READY && (key as Place).where != Where.CHECK_WORDS && !isTyping }

    // What the engine says

    private fun look() {
        val now = shown
        path.follow(before, now)
        mayAsk()
        render()
        sayNews(before, now)
        before = now
        now?.asksOwner?.let { if (it.number != asked) { asked = it.number; confirm(it) } }
        if (now?.problem != seen) showProblem(now?.problem)
        picker.look(now)
        mayAskForNotices()
    }

    fun act(act: Act) = Bound.act(act)

    fun render() {
        val (next, make) = choose(this, shown, path.places)
        if (next != key) {
            page?.left()
            val made = below?.takeIf { it.first == next }?.second ?: make()
            key = next
            page = made
            path.kept?.takeIf { it.first == next }?.let { made.restore(it.second) }
            path.kept = null
            content.removeAllViews()
            below = null
            made.root.reset()
            content.addView(made.root, FrameLayout.LayoutParams(FILL, FILL))
            hide()
            color(made.isLoud)
            closeKeyboard()
            made.root.post { if (page === made) made.takeKeyboard() }
        }
        val shown = shown
        val page = page!!
        if (shown != null) page.show(shown)
        page.arrange(content.width, content.height)
        bar.isThere = next is Place
        tabs.show(path.tab)
        showTabs()
        root.requestApplyInsets()
        busy.isThere = shown != null && shown.isBusy && !picker.isPreparing && shown.asksOwner == null
        goingBack.follow()
    }

    /** Keeps secrets out of pictures, recordings and Android's list of recent apps, also while only a swipe shows them. */
    private fun hide() {
        val hasSecret = page?.isSecret == true || below?.second?.isSecret == true
        if (hasSecret && hidesSecrets) window.addFlags(FLAG_SECURE) else window.clearFlags(FLAG_SECURE)
    }

    /** The warning goes up to the edges, and Android's own signs on it are white. */
    private fun color(isLoud: Boolean) {
        root.setBackgroundColor(color(if (isLoud) Tint.WARNING else Tint.BACKGROUND))
        val isDark = isLoud || resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES
        val both = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
        window.insetsController?.setSystemBarsAppearance(if (isDark) 0 else both, both)
    }

    private fun closeKeyboard() = getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(root.windowToken, 0)

    /** Says what became of files. */
    private fun sayNews(before: Shown?, now: Shown?) {
        val old = before?.home?.files ?: return
        for (file in now?.home?.files.orEmpty()) {
            if (old.none { it.isSending == file.isSending && it.id.contentEquals(file.id) && it.status == file.status }) say("${file.name}, ${file.status}, ${file.way}")
        }
    }

    private fun say(text: String) {
        voice.contentDescription = text
        // Once it's said, TalkBack shouldn't come across it.
        voice.postDelayed({ if (voice.contentDescription == text) voice.contentDescription = null }, 3000)
    }

    // Going from screen to screen

    fun go(place: Place) {
        path.places += place
        render()
    }

    fun go(where: Where, id: String = "", flag: Boolean = false) = go(Place(where, id, flag))

    /** What going back does now. Without anything, Android leaves Bound. */
    fun back(): (() -> Unit)? = page?.cancel ?: when {
        key is Place -> ::goBack
        key is Tab && path.tab != Tab.HOME -> ::goHome
        else -> null
    }

    @Deprecated("Android 12 has nothing newer")
    @android.annotation.SuppressLint("GestureBackNavigation")
    override fun onBackPressed() {
        @Suppress("DEPRECATION")
        back()?.invoke() ?: super.onBackPressed()
    }

    private fun goHome() {
        path.tab = Tab.HOME
        render()
    }

    fun goBack() {
        if (path.last?.where == Where.FIND_DEVICES) {
            act(Act.StopRecovering)
            // From the name, that leads to the address again.
            if (shown?.recovery is us.hauken.bound.engine.RecoveryStep.Found) return
        }
        if (path.last?.where == Where.RECOVER) path.words = ""
        path.places.removeLastOrNull()
        render()
    }

    /** Shows the screen before below this one, while the owner swipes back. */
    fun peek() {
        if (page?.cancel != null || below != null) return
        val (next, make) = choose(this, shown, if (key is Place) path.places.dropLast(1) else emptyList(), if (key is Place) path.tab else Tab.HOME)
        if (next == key) return
        val made = make()
        below = next to made
        hide()
        shown?.let { made.show(it) }
        made.arrange(content.width, content.height)
        content.addView(made.root, 0, FrameLayout.LayoutParams(FILL, FILL))
    }

    /** @param part how far the swipe is, from 0 to 1. */
    fun pull(part: Float, fromLeft: Boolean) = page?.root?.let {
        it.scaleX = 1 - 0.1f * part
        it.scaleY = it.scaleX
        it.translationX = dp(if (fromLeft) 48f else -48f) * part
        it.outlineProvider = android.view.ViewOutlineProvider.BACKGROUND
        it.elevation = dp(8f)
    }

    fun letGo() {
        page?.root?.reset()
        below?.let { content.removeView(it.second.root) }
        below = null
        hide()
    }

    private fun View.reset() {
        scaleX = 1f
        scaleY = 1f
        translationX = 0f
        elevation = 0f
    }

    // Questions

    private fun showProblem(problem: Problem?) {
        seen = problem
        if (problem == null) return
        // There's one question at a time. This one comes up again after it.
        if (question != null) { seen = null; return }
        ask(problem.title, problem.detail, null) { act(Act.SawProblem) }
    }

    /** Asks before something that can't be undone. Without [yes], it only says it. Returns what it asks with. */
    fun ask(title: String, detail: String?, yes: String?, act: () -> Unit): AlertDialog? {
        if (question != null || isFinishing) return null
        val made = AlertDialog.Builder(this).setTitle(Hyphens.breaking(title)).setMessage(detail?.let(Hyphens::breaking))
        if (yes == null) {
            made.setPositiveButton("OK") { _, _ -> act() }.setOnCancelListener { act() }
        } else {
            made.setPositiveButton(yes) { _, _ -> act() }.setNegativeButton("Cancel", null)
        }
        question = made.create().apply {
            setOnDismissListener {
                question = null
                if (!isDestroyed) look()
            }
            show()
            // Its parts can scroll, and would be gray while the keyboard is used.
            (this.window!!.decorView as ViewGroup).calm()
            // On the same side as the title.
            findViewById<android.widget.TextView>(android.R.id.message)?.textAlignment = View.TEXT_ALIGNMENT_VIEW_START
            if (yes != null) getButton(AlertDialog.BUTTON_POSITIVE).setTextColor(color(Tint.RED))
        }
        return question
    }

    private fun ViewGroup.calm() {
        defaultFocusHighlightEnabled = false
        for (part in 0 until childCount) (getChildAt(part) as? ViewGroup)?.calm()
    }

    fun removeDevice(device: ShownDevice) =
        ask("Remove ${device.name}?", "Files it already saved stay on it.", "Remove") { act(Act.RemoveDevice(device.id)) }

    fun removePerson(person: ShownPerson) = ask("Remove ${person.name}?", person.ifRemoved, "Remove") { act(Act.RemovePerson(person.id)) }

    /** Android checks that it's the owner. */
    private fun confirm(asks: AsksOwner) {
        fun answer(presence: Presence) {
            Bound.onScreen { isLeaving = false }
            act(Act.Confirm(asks.number, presence))
        }
        // Some phones ask for the PIN on a screen of its own.
        isLeaving = true
        Owner.confirm(this, asks, ::answer)
    }

    // Android's permissions and settings

    /**
     * Asks for the camera when it has to look for a code, and for the local network once that's needed: when a code is
     * there, or there are others to find. Bluetooth is only for adding.
     */
    private fun mayAsk() {
        val now = shown ?: return
        val wanted = mutableListOf<String>()
        val scans = now.adding?.step == AddingStep.Scanning || now.addingRelay?.step == AddingRelayStep.Scanning
        if (scans && !hasAskedForCamera && !hasCamera) wanted += Manifest.permission.CAMERA
        hasAskedForCamera = scans
        val isNeeded = now.adding != null || (now.home?.devices?.size ?: 0) > 1 || now.home?.people?.all?.isNotEmpty() == true
        if (isNeeded && !hasLocalNetwork && !hasAskedForNetwork) {
            hasAskedForNetwork = true
            wanted += LOCAL_NETWORK
        }
        if (now.adding != null && !hasBluetooth && !hasAskedForBluetooth) {
            hasAskedForBluetooth = true
            wanted += BLUETOOTH
        }
        if (wanted.isEmpty()) return
        isAskingForCamera = Manifest.permission.CAMERA in wanted
        isLeaving = true
        requestPermissions(wanted.toTypedArray(), 1)
    }

    private fun has(permission: String) = checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED

    val hasCamera get() = has(Manifest.permission.CAMERA)
    val hasLocalNetwork get() = Build.VERSION.SDK_INT < 37 || has(LOCAL_NETWORK)

    val hasBluetooth get() = !packageManager.hasSystemFeature(PackageManager.FEATURE_BLUETOOTH_LE) || BLUETOOTH.all(::has)
    /** What's missing to find the device that's to be added. Nothing while Android still asks. */
    val cannotFind get() = when {
        isLeaving || hasLocalNetwork && hasBluetooth -> null
        hasLocalNetwork -> "Connect both devices to the same Wi-Fi."
        else -> "Bound can't find the other device."
    }

    /** What Android's settings call the local network and Bluetooth. */
    val nearbyName by lazy { packageManager.getPermissionGroupInfo("android.permission-group.NEARBY_DEVICES", 0).loadLabel(packageManager).toString() }

    val mayNotify get() = Notices.areAllowed(this)

    /** Asks once the first file is on its way, as it's clear then what for. */
    private fun mayAskForNotices() {
        val now = shown ?: return
        if (question == null && !isLeaving && now.choices.notifies && now.home?.files?.any { !it.isOver } == true) askForNotices()
    }

    /** Returns whether Android asks now. It only does so a few times. */
    private fun askForNotices(): Boolean {
        if (Build.VERSION.SDK_INT < 33 || hasAskedForNotices || mayNotify) return false
        hasAskedForNotices = true
        isLeaving = true
        requestPermissions(arrayOf(NOTICES), 2)
        return true
    }

    /** The owner wants them. If Android doesn't ask anymore, its settings are the only way. */
    fun allowNotices() {
        if (!mayNotify && !askForNotices()) open(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, packageName))
    }

    override fun onRequestPermissionsResult(request: Int, names: Array<String>, results: IntArray) {
        super.onRequestPermissionsResult(request, names, results)
        isLeaving = false
        isAskingForCamera = false
        // What didn't work before may work now.
        Bound.act(Act.Woke)
        Bound.aside { Push.look() }
        render()
    }

    fun openSettings() = open(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)))

    fun openPage(address: String) = open(Intent(Intent.ACTION_VIEW, Uri.parse(address)))

    /** @param request if something comes back to [onActivityResult]. */
    fun open(intent: Intent, request: Int = -1) {
        try {
            startActivityForResult(intent, request)
            isLeaving = true
        } catch (error: android.content.ActivityNotFoundException) {
            Bound.note("Nothing opens it", error)
            ask("Not opened", "No app on this phone can open it.", null) {}
        }
    }

    companion object {
        /** For a notification: opens the file with this ID in hex, and whether it goes from here. */
        const val FILE = "file"
        const val IS_SENDING = "sending"
        /** The owner sees it. */
        @Volatile var isOpen = false
            private set
        private val BLUETOOTH = listOf(Manifest.permission.BLUETOOTH_SCAN, Manifest.permission.BLUETOOTH_CONNECT)
        private const val LOCAL_NETWORK = "android.permission.ACCESS_LOCAL_NETWORK"
        /** Each is asked once, also if the window is made again meanwhile. */
        private var asked = 0u
        /** For the screen that looks for a code now. */
        private var hasAskedForCamera = false
        private var hasAskedForNetwork = false
        private var hasAskedForBluetooth = false
        private var hasAskedForNotices = false
        private const val NOTICES = "android.permission.POST_NOTIFICATIONS"
    }
}

/** Android's way back. From version 14 on, a swipe shows where it leads before the finger is lifted. */
class GoingBack(private val window: Window) {
    private val callback: android.window.OnBackInvokedCallback? = when {
        Build.VERSION.SDK_INT >= 34 -> Animated.make(window)
        Build.VERSION.SDK_INT >= 33 -> android.window.OnBackInvokedCallback { window.back()?.invoke() }
        else -> null
    }
    private var isOurs = false

    /** Without anything to go back to here, Android shows its own way out of Bound. */
    fun follow() {
        if (Build.VERSION.SDK_INT < 33) return
        val isNow = window.back() != null
        if (isNow == isOurs) return
        isOurs = isNow
        val all = window.onBackInvokedDispatcher
        if (isNow) all.registerOnBackInvokedCallback(android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT, callback!!) else all.unregisterOnBackInvokedCallback(callback!!)
    }

    @androidx.annotation.RequiresApi(34)
    private object Animated {
        fun make(window: Window) = object : android.window.OnBackAnimationCallback {
            override fun onBackStarted(event: android.window.BackEvent) { if (canMove()) window.peek() }
            override fun onBackProgressed(event: android.window.BackEvent) {
                if (canMove()) window.pull(event.progress, event.swipeEdge == android.window.BackEvent.EDGE_LEFT)
            }
            override fun onBackCancelled() = window.letGo()
            override fun onBackInvoked() {
                val back = window.back()
                back?.invoke()
                // It may still be the same screen, until the engine has answered.
                window.letGo()
            }
        }
    }
}

/** The four tabs, each with an icon and its name. */
class TabBar(private val window: Window, private val chosen: (Tab) -> Unit) : LinearLayout(window) {
    private val all = Tab.entries.associateWith { tab ->
        val icon = window.icon(tab.icon)
        val round = FrameLayout(window).apply { addView(icon, FrameLayout.LayoutParams(context.dp(24), context.dp(24), Gravity.CENTER)) }
        val name = window.text(tab.title, Type.SECONDARY).apply {
            setTextSize(android.util.TypedValue.COMPLEX_UNIT_SP, 12f)
            maxLines = 1
            hide()
        }
        LinearLayout(window).apply {
            orientation = VERTICAL
            gravity = Gravity.CENTER
            minimumHeight = context.dp(64)
            pad(Space.TINY, 6)
            addView(round, LayoutParams(context.dp(56), context.dp(30)))
            addView(name, LayoutParams(WRAP, WRAP))
            background = context.touchable(null, 24)
            isFocusable = true
            contentDescription = tab.title
            accessibilityDelegate = Named(android.widget.TabWidget::class.java)
            setOnClickListener { chosen(tab) }
        }
    }
    var isAtSide = false
        private set

    init {
        setBackgroundColor(window.color(Tint.BACKGROUND))
    }

    fun layOut(atSide: Boolean) {
        isAtSide = atSide
        orientation = if (atSide) VERTICAL else HORIZONTAL
        gravity = if (atSide) Gravity.TOP else Gravity.CENTER
        removeAllViews()
        for (tab in all.values) addView(tab, if (atSide) LayoutParams(context.dp(80), 0, 1f) else LayoutParams(0, WRAP, 1f))
    }

    /** At the side, they stay together at the top where there's more room than they need. */
    override fun onMeasure(width: Int, height: Int) {
        weightSum = if (isAtSide) maxOf(all.size.toFloat(), (MeasureSpec.getSize(height) - paddingBottom) / context.dp(88f)) else 0f
        super.onMeasure(width, height)
    }

    fun show(chosen: Tab) {
        for ((tab, view) in all) {
            val isOn = tab == chosen
            view.isSelected = isOn
            val round = view.getChildAt(0) as FrameLayout
            round.background = if (isOn) window.outlined(Tint.SOFT, 1000) else null
            (round.getChildAt(0) as android.widget.ImageView).imageTintList = ColorStateList.valueOf(window.color(if (isOn) Tint.LINK else Tint.SECONDARY))
            (view.getChildAt(1) as android.widget.TextView).style(if (isOn) Type.LINK else Type.SECONDARY)
            (view.getChildAt(1) as android.widget.TextView).setTextSize(android.util.TypedValue.COMPLEX_UNIT_SP, 12f)
        }
    }
}
