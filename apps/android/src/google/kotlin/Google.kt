package us.hauken.bound

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import com.google.android.gms.common.ConnectionResult
import com.google.android.gms.common.GoogleApiAvailabilityLight
import com.google.android.gms.tasks.Task
import com.google.android.gms.tasks.Tasks
import com.google.firebase.FirebaseApp
import com.google.firebase.FirebaseOptions
import com.google.firebase.installations.FirebaseInstallations
import com.google.firebase.messaging.FirebaseMessaging
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import java.util.concurrent.TimeUnit

/** Without the values of a project, this build has no push. */
fun googleWaker(context: Context): Waker? =
    if (listOf(BuildConfig.PROJECT_ID, BuildConfig.PROJECT_NUMBER, BuildConfig.APP_ID, BuildConfig.API_KEY).any { it == "" }) null else Google(context)

/** Firebase Cloud Messaging. Its library starts nothing by itself: the manifest says so. */
private class Google(private val context: Context) : Waker {
    override val isHere get() = GoogleApiAvailabilityLight.getInstance().isGooglePlayServicesAvailable(context) == ConnectionResult.SUCCESS

    override fun prepare() {
        if (FirebaseApp.getApps(context).isNotEmpty()) return
        FirebaseApp.initializeApp(context, FirebaseOptions.Builder().setProjectId(BuildConfig.PROJECT_ID).setGcmSenderId(BuildConfig.PROJECT_NUMBER)
            .setApplicationId(BuildConfig.APP_ID).setApiKey(BuildConfig.API_KEY).build())
    }

    override fun begin() {
        prepare()
        wait(FirebaseMessaging.getInstance().register())
    }

    /** The ID stays at Google until it's deleted there. */
    override fun end() {
        prepare()
        wait(FirebaseMessaging.getInstance().unregister())
        wait(FirebaseInstallations.getInstance().delete())
    }

    private fun wait(task: Task<Void>) { Tasks.await(task, 1, TimeUnit.MINUTES) }
}

/** What comes from Google. Only its library can call this. */
class FromGoogle : FirebaseMessagingService() {
    override fun onRegistered(installationId: String) = Push.got(installationId)

    override fun onMessageReceived(message: RemoteMessage) = Push.arrived(this)

    /** There were too many, or this phone was off for weeks. */
    override fun onDeletedMessages() = Push.arrived(this)
}

/** After an update of the app, Google and the relay hear from it again, even if it isn't opened. */
class Updated : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) { if (Push.isOn) Fetch.begin(context, false) }
}
