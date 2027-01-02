package us.hauken.bound

import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.PushState
import us.hauken.bound.engine.Reach
import us.hauken.bound.engine.RelayState

/** What can wake Bound: Google's push service, or what tests have for it. */
interface Waker {
    /** Whether this phone has it. */
    val isHere: Boolean
    /** Gets ready for what comes from there, and asks it for nothing. */
    fun prepare()
    /** Asks for an ID, which comes to [Push.got]. It can take long, and fail in any way. */
    fun begin()
    /** Has it forget this phone. The same goes for this. */
    fun end()
}

/**
 * Has the relay wake Bound once there's a file, through Google. Google only learns that there's something. Whether it's asked
 * at all is up to the engine: only if the owner wants notifications, and their relay can do that.
 */
object Push {
    private val waker by lazy { pretendWaker(Bound.app) ?: googleWaker(Bound.app) }
    /** Google can take its time, so this is apart from everything else. */
    private val work by lazy { Executors.newSingleThreadScheduledExecutor() }
    private val kept by lazy { Bound.app.getSharedPreferences("push", Context.MODE_PRIVATE) }
    private var id: String? = null
    private var said: Reach? = null
    @Volatile private var isWanted = false
    /** Google has heard from this Bound since it started. */
    private var hasBegun = false
    private var failures = 0

    /** Google may know this phone. That stays so until it has confirmed the end. */
    var isOn: Boolean
        get() = kept.getBoolean("is-on", false)
        private set(now) { kept.edit().putBoolean("is-on", now).commit() }

    /** Whether the relay wakes Bound. If not, files wait until Bound is open, and the settings say so. */
    val works get() = Bound.shown?.push == PushState.ON

    /** Android has started Bound, and that may be because of a message. */
    fun prepare() { if (isOn) waker?.prepare() }

    /** Tells the engine how the relay can reach this phone. The owner may have changed Android's settings. */
    @Synchronized
    fun look(isNew: Boolean = false) {
        val now = if (waker?.isHere != true || !Notices.areAllowed(Bound.app)) Reach.Never else id?.let { Reach.At(it) } ?: Reach.Possible
        if (now == said && !isNew) return
        said = now
        Bound.act(Act.SetReach(now))
    }

    /** Does what the engine says. */
    fun follow(state: PushState) {
        isWanted = when (state) {
            PushState.UNKNOWN -> return
            PushState.OFF -> false
            PushState.WANTED, PushState.ON -> true
        }
        if (if (isWanted) !hasBegun else isOn) work.execute(::settle)
    }

    private fun settle() {
        val (waker, wanted) = (waker ?: return) to isWanted
        if (if (wanted) hasBegun else !isOn) return
        try {
            if (wanted) {
                isOn = true
                // First, as the same can be wanted again while it's on its way.
                hasBegun = true
                waker.begin()
            } else {
                waker.end()
                isOn = false
                hasBegun = false
                synchronized(this) { id = null }
                look()
            }
            failures = 0
        } catch (error: Exception) {
            if (wanted) hasBegun = false
            Bound.note("Nothing from Google", error)
            // Up to an hour. It's tried again at the next start too.
            work.schedule(::settle, 30L shl minOf(failures++, 7), TimeUnit.SECONDS)
        }
    }

    /** Google has an ID for this phone. It often says the same again. */
    fun got(id: String) {
        // It can come late.
        if (!isOn) return
        synchronized(this) { this.id = id }
        look()
    }

    /** Google says that there's something at the relay. */
    fun arrived(context: Context) { if (isOn) Fetch.begin(context, true) }
}

/** Asks the relay what there is, while Bound is closed. Android gives this a few minutes, and no notification is needed. */
class Fetch : JobService() {
    override fun onStartJob(job: JobParameters): Boolean {
        // Android may have ended Bound since then, or this goes on after an earlier job.
        if (!isAwake.getAndSet(false)) wake()
        val begun = Notices.told
        thread {
            Carry.waitForQuiet()
            val isOnline = Bound.shown?.home?.relay?.state == RelayState.ONLINE
            if (job.extras.getBoolean(HAS_FILE) && !isOnline && Notices.told == begun && !Window.isOpen) Notices.tellWaiting(this)
            jobFinished(job, false)
        }
        return true
    }

    /** It took too long, or the network is gone. Android starts this again later if a file is still on its way. */
    override fun onStopJob(job: JobParameters) = Carry.isMoving

    companion object {
        private const val HAS_FILE = "has-file"
        private val isAwake = AtomicBoolean()

        fun begin(context: Context, hasFile: Boolean) {
            // Now, as Android may take a moment for the job.
            wake()
            isAwake.set(true)
            val job = JobInfo.Builder(2, ComponentName(context, Fetch::class.java)).setExpedited(true).setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                .setExtras(android.os.PersistableBundle().apply { putBoolean(HAS_FILE, hasFile) }).build()
            context.getSystemService(JobScheduler::class.java).schedule(job)
        }

        /** A connection from before is likely to be dead, as the relay tells only those through Google that it can't reach. */
        private fun wake() { if (Carry.isMoving) Bound.start() else Bound.act(Act.Woke) }
    }
}
