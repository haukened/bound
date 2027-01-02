package us.hauken.bound

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Notice
import us.hauken.bound.engine.NoticeKind

/** What Android tells the owner for Bound. What's in it and when is up to the engine. */
object Notices {
    private const val FILES = "files"
    private const val SENT = "sent"
    const val MOVING = "moving"
    /** A file can come and go at once, if the owner sends it to themselves. */
    private const val INCOMING = 1
    private const val OUTGOING = 2
    /** A file that Bound couldn't ask the relay about. */
    private const val WAITING = 3

    /** How often the owner was told something since Bound started. */
    @Volatile var told = 0
        private set

    private val Context.notices get() = getSystemService(NotificationManager::class.java)

    /** Android has the owner decide for each of these whether it makes a sound. */
    fun makeChannels(context: Context) = context.notices.createNotificationChannels(listOf(
        NotificationChannel(FILES, "Files", NotificationManager.IMPORTANCE_DEFAULT),
        NotificationChannel(SENT, "Sent files", NotificationManager.IMPORTANCE_LOW),
        NotificationChannel(MOVING, "Moving files", NotificationManager.IMPORTANCE_MIN),
    ))

    fun opening(context: Context): Intent = Intent(context, Window::class.java)

    fun areAllowed(context: Context) = context.notices.areNotificationsEnabled()

    /** There's a file at the relay, and no way to find out more. */
    fun tellWaiting(context: Context) = context.notices.notify(WAITING, Notification.Builder(context, FILES)
        .setSmallIcon(R.drawable.notice).setContentTitle("A file is waiting").setContentText("Open Bound to get it.").setAutoCancel(true)
        // It names nobody, so a locked phone can show it.
        .setVisibility(Notification.VISIBILITY_PUBLIC)
        .setContentIntent(PendingIntent.getActivity(context, 0, opening(context), PendingIntent.FLAG_IMMUTABLE)).build())

    fun forgetWaiting(context: Context) = context.notices.cancel(WAITING)

    fun tell(context: Context, notice: Notice) {
        if (!notice.isSending) {
            told++
            forgetWaiting(context)
        }
        val id = notice.file.toHexString()
        fun made(title: String) = Notification.Builder(context, if (notice.hasSound) FILES else SENT).setSmallIcon(R.drawable.notice).setContentTitle(title)
        // Android tells them apart by the identifier, and not by what else is in them.
        val open = opening(context).setIdentifier("$id ${notice.isSending}").putExtra(Window.FILE, id).putExtra(Window.IS_SENDING, notice.isSending)
        val note = made(notice.title).setContentText(notice.text).setAutoCancel(true)
            .setContentIntent(PendingIntent.getActivity(context, 0, open, PendingIntent.FLAG_IMMUTABLE))
            // Where the owner hides what's private on the lock screen, it names no file and nobody. Without a public version, Android
            // only says that there's something from Bound.
            .setVisibility(Notification.VISIBILITY_PRIVATE)
        if (notice.kind == NoticeKind.ASKS) note.setPublicVersion(made("A file is waiting").build())
        if (notice.kind == NoticeKind.ASKS) for (act in listOf(Answer.DECLINE, Answer.SAVE)) {
            val intent = Intent(context, Answer::class.java).setAction(act).setIdentifier(id).putExtra(Window.FILE, notice.file)
            val pending = PendingIntent.getBroadcast(context, 0, intent, PendingIntent.FLAG_IMMUTABLE)
            note.addAction(Notification.Action.Builder(null, act, pending).setAuthenticationRequired(true).build())
        }
        context.notices.notify(id, if (notice.isSending) OUTGOING else INCOMING, note.build())
    }

    fun takeBack(context: Context, file: ByteArray) = context.notices.cancel(file.toHexString(), INCOMING)

    fun clear(context: Context) = context.notices.cancelAll()
}

/** A button in a notification. Only Bound's own notifications can press it. */
class Answer : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val file = intent.getByteArrayExtra(Window.FILE) ?: return
        // This goes away once the engine has done it, but that may take a moment if Bound has to start first.
        Notices.takeBack(context, file)
        Bound.act(if (intent.action == SAVE) Act.Save(file) else Act.Decline(file))
    }

    companion object {
        /** They're also what's on the buttons. */
        const val SAVE = "Save"
        const val DECLINE = "Decline"
    }
}
