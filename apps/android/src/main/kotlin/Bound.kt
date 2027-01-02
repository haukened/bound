package us.hauken.bound

import android.app.Application
import android.content.pm.PackageManager
import android.net.wifi.WifiManager
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.system.ErrnoException
import android.util.Log
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import us.hauken.bound.android.AndroidSafe
import us.hauken.bound.android.FromApp
import us.hauken.bound.android.start as startEngine
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Engine
import us.hauken.bound.engine.Notice
import us.hauken.bound.engine.Screen
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.Stage

class App : Application() {
    override fun onCreate() {
        super.onCreate()
        Bound.app = this
        Notices.makeChannels(this)
        Picker.clear()
    }
}

/** The engine, and what it shows. There's one for the whole app, whichever part of it runs. */
object Bound : Screen {
    lateinit var app: Application
    private val main = Handler(Looper.getMainLooper())
    /** Everything for the engine goes through here, in order, so that the screen never waits. */
    private val work = Executors.newSingleThreadExecutor()
    private var engine: Engine? = null
    private var nearby: WifiManager.MulticastLock? = null
    private val networks by lazy { Networks(app) }
    /** Needs the engine's library, so it waits for the first use. */
    val safe by lazy { AndroidSafe(AndroidKeystore(app)) }
    private val isLooking = AtomicBoolean()

    val hasCamera get() = app.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)

    /** Hears after each change, on the main thread. */
    var watcher: (() -> Unit)? = null
    var shown: Shown? = null
        private set
    /** The engine didn't start. */
    var hasFailed = false
        private set
    /** Tests can show something else than how things are. */
    var pretends: ((Shown) -> Shown)? = null
    /** Debug builds allow pictures of recovery words, unless a test wants to see that there are none. */
    var isSecret = false

    fun start() = work.execute {
        if (engine != null) return@execute
        try {
            prepareTry(app)
            // Without it, Wi-Fi hardware may drop what other devices say about themselves.
            nearby = app.getSystemService(WifiManager::class.java).createMulticastLock("bound").apply { acquire() }
            val downloads = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
            val fromApp = FromApp(safe, Web, Photos(app), Bluetooth(app), networks.cellular, hasCamera, networks.isMetered)
            engine = startEngine(File(app.noBackupFilesDir, "bound").path, downloads.path, this, fromApp)
            networks.watch { act(Act.Metered(it)) }
            hasFailed = false
        } catch (error: Exception) {
            note("The engine didn't start", error)
            hasFailed = true
        }
        changed()
    }

    fun act(act: Act) {
        Carry.begin(app, act)
        start()
        work.execute { engine?.act(act) }
    }

    /** Does something that can take long, in order with everything else for the engine. */
    fun aside(act: () -> Unit) = work.execute(act)

    /** The engine calls this on a thread of its own. */
    override fun changed() {
        if (!isLooking.compareAndSet(false, true)) return
        work.execute {
            isLooking.set(false)
            val now = engine?.shown()?.let { pretends?.invoke(it) ?: it }
            main.post {
                val isGone = now?.stage == Stage.NEW || now?.stage == Stage.REMOVED
                // There's no identity here, or not anymore.
                if (isGone && shown?.stage != now?.stage) Notices.clear(app)
                shown = now
                watcher?.invoke()
            }
        }
    }

    override fun tell(notice: Notice) = Notices.tell(app, notice)
    override fun takeBack(file: ByteArray) = Notices.takeBack(app, file)

    fun onScreen(act: () -> Unit) { main.post(act) }

    /** Writes to Android's log, which bug reports contain. What an error says may name a file, so only its kind and place are there. */
    fun note(what: String, error: Exception) {
        val number = generateSequence<Throwable>(error) { it.cause }.firstNotNullOfOrNull { it as? ErrnoException }?.let { " ${it.errno}" } ?: ""
        val place = error.stackTrace.firstOrNull { it.className.startsWith("us.hauken.bound") }?.let { " at ${it.fileName}:${it.lineNumber}" } ?: ""
        Log.w("Bound", "$what: ${error.javaClass.simpleName}$number$place")
    }
}

