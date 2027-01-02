package us.hauken.bound

import android.app.Application
import android.content.Context
import android.content.Intent
import android.system.Os
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import kotlin.concurrent.thread

// Only in a build for tests.

/** A test needs pictures of codes, unless it wants to see that there are none. */
var hidesSecrets = false

private val Context.tries get() = getSharedPreferences("try", Context.MODE_PRIVATE)

/** Remembers where the test relay is: --es relay 10.0.2.2:8080 */
fun readTry(context: Context, intent: Intent) {
    intent.getStringExtra("relay")?.let { context.tries.edit().putString("relay", it).commit() }
}

/**
 * The test relay has no TLS, and the engine only allows that on its own device. This passes its bytes on to the one on the
 * computer that runs the emulator.
 */
fun prepareTry(app: Application) {
    val (host, port) = app.tries.getString("relay", null)?.split(":") ?: return
    val here = ServerSocket(0, 50, InetAddress.getByName("127.0.0.1"))
    Os.setenv("BOUND_TEST_RELAY", "http://127.0.0.1:${here.localPort}", true)
    thread(isDaemon = true) {
        while (true) {
            val near = here.accept()
            thread(isDaemon = true) {
                val far = Socket()
                try { far.connect(InetSocketAddress(host, port.toInt()), 10_000) } catch (_: Exception) { near.close(); return@thread }
                pass(near, far)
                pass(far, near)
            }
        }
    }
}

private fun pass(from: Socket, to: Socket) = thread(isDaemon = true) {
    try { from.getInputStream().copyTo(to.getOutputStream()); to.shutdownOutput() } catch (_: Exception) { from.close(); to.close() }
}
