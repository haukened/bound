package us.hauken.bound

import android.content.ContentResolver
import android.content.ContentValues
import android.content.Context
import android.graphics.BitmapFactory
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Bundle
import android.provider.MediaStore
import android.provider.MediaStore.MediaColumns.DISPLAY_NAME
import android.provider.MediaStore.MediaColumns.IS_PENDING
import android.provider.MediaStore.MediaColumns.MIME_TYPE
import android.system.ErrnoException
import android.system.OsConstants.ENOSPC
import java.io.File
import java.io.FileOutputStream
import us.hauken.bound.android.NoPhotos
import us.hauken.bound.android.PhotoLibrary
import us.hauken.bound.android.PhotoState

/**
 * The phone's photos and videos. It needs no permission, as these are Bound's own. An entry that Bound never finished is
 * seen by nobody else, and Android deletes it after 7 days.
 */
class Photos(context: Context) : PhotoLibrary {
    private val library: ContentResolver = context.contentResolver

    override fun begin(name: String, mediaType: String): String? = attempt {
        val place = when {
            mediaType.startsWith("image/") -> MediaStore.Images.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
            mediaType.startsWith("video/") -> MediaStore.Video.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
            else -> return@attempt null
        }
        val new = ContentValues().apply { put(DISPLAY_NAME, name); put(MIME_TYPE, mediaType); put(IS_PENDING, 1) }
        // That's how Android says that it doesn't take a type.
        try { library.insert(place, new) ?: throw NoPhotos.Unavailable() } catch (_: IllegalArgumentException) { null }?.toString()
    }

    override fun finish(place: String, file: String) = attempt {
        // Android believes whatever type it's told, and would show a picture that isn't one.
        if (!isShown("/images/" in place, file)) return@attempt false
        val entry = Uri.parse(place)
        (library.openFileDescriptor(entry, "w") ?: throw NoPhotos.Unavailable()).use { to ->
            FileOutputStream(to.fileDescriptor).let { out -> File(file).inputStream().use { it.copyTo(out, 1 shl 20) } }
            to.fileDescriptor.sync()
        }
        if (library.update(entry, ContentValues().apply { put(IS_PENDING, 0) }, null, null) != 1) throw NoPhotos.Unavailable()
        true
    }

    override fun state(place: String) = attempt { stateOf(place) }

    private fun stateOf(place: String): PhotoState {
        val found = library.query(Uri.parse(place), arrayOf(IS_PENDING), withUnfinished(), null) ?: throw NoPhotos.Unavailable()
        return found.use { if (!it.moveToFirst()) PhotoState.GONE else if (it.getInt(0) == 1) PhotoState.UNFINISHED else PhotoState.THERE }
    }

    override fun discard(place: String) = attempt {
        if (stateOf(place) == PhotoState.UNFINISHED) library.delete(Uri.parse(place), null)
        Unit
    }

    private fun withUnfinished() = Bundle().apply { putInt(MediaStore.QUERY_ARG_MATCH_PENDING, MediaStore.MATCH_INCLUDE) }

    /** Whether Android can find out how large the picture is. */
    private fun isShown(isPicture: Boolean, file: String): Boolean {
        if (isPicture) return BitmapFactory.Options().apply { inJustDecodeBounds = true; BitmapFactory.decodeFile(file, this) }.outWidth > 0
        val video = MediaMetadataRetriever()
        return try {
            video.setDataSource(file)
            video.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH) != null
        } catch (_: RuntimeException) { false } finally { video.release() }
    }

    private fun <T> attempt(act: () -> T): T = try { act() } catch (error: NoPhotos) { throw error } catch (error: Exception) {
        Bound.note("The photo library can't be used", error)
        val isFull = generateSequence<Throwable>(error) { it.cause }.any { it is ErrnoException && it.errno == ENOSPC }
        throw if (isFull) NoPhotos.Full() else NoPhotos.Unavailable()
    }
}
