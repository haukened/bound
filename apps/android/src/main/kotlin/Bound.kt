package us.hauken.bound

import android.app.Application
import android.content.pm.PackageManager
import android.net.wifi.WifiManager
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.util.Log
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Engine
import us.hauken.bound.engine.Notice
import us.hauken.bound.engine.Screen
import us.hauken.bound.engine.Shown

class App : Application() {
    override fun onCreate() {
        super.onCreate()
        Bound.app = this
        Picker.clear()
    }
}

/** Without a screen lock, there's nothing to confirm with. Once it's [LOST], a new one doesn't help anymore. */
enum class Lock { FINE, NONE, LOST }

/** What Android does for the engine, apart from the screens. */
interface Platform {
    /** Whether this phone can confirm changes. */
    val lock: Lock
    /** Starts the engine with what Android has for it. It keeps its own things in [folder], and saves files in [received]. */
    fun start(app: Application, folder: String, received: String, screen: Screen): Engine
    fun tell(notice: Notice)
    fun takeBack(file: ByteArray)
    /** The owner's identity is gone, and with it everything that Android still shows or does for it. */
    fun forget()
}

/** The engine, and what it shows. There's one for the whole app, whichever part of it runs. */
object Bound : Screen {
    lateinit var app: Application
    var platform: Platform = PlainPlatform
    private val main = Handler(Looper.getMainLooper())
    /** Everything for the engine goes through here, in order, so that the screen never waits. */
    private val work = Executors.newSingleThreadExecutor()
    private var engine: Engine? = null
    private var nearby: WifiManager.MulticastLock? = null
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
            engine = platform.start(app, File(app.noBackupFilesDir, "bound").path, downloads.path, this)
            hasFailed = false
        } catch (error: Exception) {
            note("The engine didn't start", error)
            hasFailed = true
        }
        changed()
    }

    fun act(act: Act) {
        start()
        work.execute { engine?.act(act) }
    }

    /** The engine calls this on a thread of its own. */
    override fun changed() {
        if (!isLooking.compareAndSet(false, true)) return
        work.execute {
            isLooking.set(false)
            val now = engine?.shown()?.let { pretends?.invoke(it) ?: it }
            main.post {
                shown = now
                watcher?.invoke()
            }
        }
    }

    override fun tell(notice: Notice) = platform.tell(notice)
    override fun takeBack(file: ByteArray) = platform.takeBack(file)

    fun onScreen(act: () -> Unit) { main.post(act) }

    fun note(what: String, error: Exception) { Log.w("Bound", what, error) }
}

