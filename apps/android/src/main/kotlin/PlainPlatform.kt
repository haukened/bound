package us.hauken.bound

import android.app.Application
import android.app.KeyguardManager
import android.content.ContentValues
import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.Uri
import android.os.Bundle
import android.provider.MediaStore
import android.provider.MediaStore.MediaColumns
import android.util.Log
import java.io.File
import java.io.FileOutputStream
import us.hauken.bound.android.PhotoLibrary
import us.hauken.bound.android.ScreenLock
import us.hauken.bound.android.start
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Engine
import us.hauken.bound.engine.Notice
import us.hauken.bound.engine.Screen

// LATER: the real one takes this file's place. This one has no keys of its own, says notices only to Android's log, and
// doesn't go on once Android closes Bound.

object PlainPlatform : Platform {
    override var receivesWhileClosed = false

    override fun start(app: Application, folder: String, received: String, screen: Screen): Engine {
        val network = app.getSystemService(ConnectivityManager::class.java)
        val engine = start(folder, received, screen, Photos(app), HasLock(app), Bound.hasCamera, isCellular(network.getNetworkCapabilities(network.activeNetwork)))
        network.registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
            private var was: Boolean? = null
            override fun onCapabilitiesChanged(network: Network, can: NetworkCapabilities) {
                val isNow = isCellular(can)
                if (isNow != was) Bound.act(Act.Metered(isNow))
                was = isNow
            }
        })
        return engine
    }

    private fun isCellular(can: NetworkCapabilities?) = can?.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) == true

    override fun tell(notice: Notice) { Log.i("Bound", "Notice: ${notice.title}, ${notice.text}") }
    override fun takeBack(file: ByteArray) {}
    override fun forget() {}
}

private class HasLock(private val context: Context) : ScreenLock {
    override fun isThere() = context.getSystemService(KeyguardManager::class.java).isDeviceSecure
}

/** Android's photo library. Bound may add to it without asking, and only ever sees what it added itself. */
private class Photos(private val context: Context) : PhotoLibrary {
    private val resolver get() = context.contentResolver

    override fun begin(name: String, mediaType: String): String? = try {
        val all = if (mediaType.startsWith("video/")) MediaStore.Video.Media.EXTERNAL_CONTENT_URI else MediaStore.Images.Media.EXTERNAL_CONTENT_URI
        resolver.insert(all, ContentValues().apply {
            put(MediaColumns.DISPLAY_NAME, name)
            put(MediaColumns.MIME_TYPE, mediaType)
            put(MediaColumns.IS_PENDING, 1)
        })?.toString()
    } catch (error: Exception) {
        // It doesn't take every kind of picture.
        Bound.note("Not for Photos", error)
        null
    }

    override fun finish(place: String, file: String): Boolean = try {
        resolver.openFileDescriptor(Uri.parse(place), "w")!!.use { into ->
            FileOutputStream(into.fileDescriptor).use { output ->
                File(file).inputStream().use { it.copyTo(output) }
                output.fd.sync()
            }
        }
        resolver.update(Uri.parse(place), ContentValues().apply { put(MediaColumns.IS_PENDING, 0) }, null, null) == 1
    } catch (error: Exception) {
        Bound.note("Not in Photos", error)
        false
    }

    override fun isThere(place: String): Boolean? {
        val all = Bundle().apply { putInt(MediaStore.QUERY_ARG_MATCH_PENDING, MediaStore.MATCH_INCLUDE) }
        return resolver.query(Uri.parse(place), arrayOf(MediaColumns.IS_PENDING), all, null)?.use { if (it.moveToFirst()) it.getInt(0) == 0 else null }
    }

    override fun discard(place: String) { resolver.delete(Uri.parse(place), null, null) }
}
