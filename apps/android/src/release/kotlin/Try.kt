package us.hauken.bound

import android.app.Application
import android.content.Context
import android.content.Intent

// What the tests need is only in a build for them.

/** No picture of the screen shows recovery words or codes. */
const val hidesSecrets = true

fun readTry(context: Context, intent: Intent) {}
fun prepareTry(app: Application) {}
fun pretendWaker(context: Context): Waker? = null
