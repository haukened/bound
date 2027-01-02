package us.hauken.bound

import android.app.Notification
import android.app.PendingIntent
import android.app.Service
import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
import android.os.Build
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread
import us.hauken.bound.engine.Act

/**
 * Keeps Bound running while a file moves, also after the owner leaves, with a notification for just as long. Android has
 * jobs for that from version 14 on. Before, it takes a [CarryBefore14].
 */
// Nothing starts it before version 14.
@android.annotation.SuppressLint("NewApi", "InlinedApi")
class Carry : JobService() {
    override fun onStartJob(job: JobParameters): Boolean {
        setNotification(job, 2, note(this), JOB_END_NOTIFICATION_POLICY_REMOVE)
        Bound.start()
        untilQuiet { jobFinished(job, false) }
        return true
    }

    /** Android needs the network or the memory. It starts this again later. */
    override fun onStopJob(job: JobParameters) = true

    companion object {
        private val isOn = AtomicBoolean()

        /** Call it while the window is there, or when the owner pressed something in a notification. */
        fun begin(context: Context) {
            // The one that's there carries this file too.
            if (!isOn.compareAndSet(false, true)) return
            val hasBegun = if (Build.VERSION.SDK_INT < 34) CarryBefore14.begin(context) else {
                val job = JobInfo.Builder(1, ComponentName(context, Carry::class.java)).setUserInitiated(true)
                    .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY).setEstimatedNetworkBytes(1 shl 20, 1 shl 20).build()
                context.getSystemService(JobScheduler::class.java).schedule(job) == JobScheduler.RESULT_SUCCESS
            }
            if (!hasBegun) isOn.set(false)
        }

        /** What comes next is likely to move a file. */
        fun begin(context: Context, act: Act) { if (act is Act.Send || act is Act.Save || act is Act.Retry || act is Act.GoNow) begin(context) }

        fun note(context: Context): Notification = Notification.Builder(context, Notices.MOVING).setSmallIcon(R.drawable.notice).setContentTitle("Moving files")
            // Otherwise Android may fold it up with a file that waits for an answer, and hide the buttons of that.
            .setGroup(Notices.MOVING).setContentIntent(PendingIntent.getActivity(context, 0, Notices.opening(context), PendingIntent.FLAG_IMMUTABLE)).setOngoing(true).build()

        val isMoving get() = Bound.shown?.let { it.isBusy && it.asksOwner == null || it.home?.files.orEmpty().any { file -> file.moved != null } } ?: !Bound.hasFailed

        fun untilQuiet(then: () -> Unit) = thread {
            waitForQuiet()
            isOn.set(false)
            then()
        }

        /** Waits until nothing has moved for a while. Between two files, or while Bound looks for a way, nothing moves either. */
        fun waitForQuiet() {
            var quiet = 0
            while (quiet < 20) {
                Thread.sleep(500)
                quiet = if (isMoving) 0 else quiet + 1
            }
        }
    }
}

class CarryBefore14 : Service() {
    override fun onBind(intent: Intent?) = null

    override fun onStartCommand(intent: Intent?, flags: Int, id: Int): Int {
        startForeground(2, Carry.note(this), FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        Bound.start()
        // If another one began just now, this leaves it alone.
        Carry.untilQuiet { stopSelf(id) }
        return START_NOT_STICKY
    }

    companion object {
        fun begin(context: Context) = try {
            context.startForegroundService(Intent(context, CarryBefore14::class.java)) != null
        } catch (error: IllegalStateException) {
            // It's up to Android. Until it ends Bound, files move all the same.
            Bound.note("Files may not go on", error)
            false
        }
    }
}
