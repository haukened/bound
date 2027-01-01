package us.hauken.bound

import android.app.DownloadManager
import android.content.ClipData
import android.content.ContentUris
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.MediaStore
import android.webkit.MimeTypeMap
import java.io.File
import us.hauken.bound.engine.ShownFile

/** Files that are on this phone now. Bound never opens one itself. */
object Saved {
    /** What other apps can open it by. Nothing if it was moved or deleted. */
    private fun find(context: Context, file: ShownFile): Uri? {
        val place = file.place ?: return null
        if (file.isInPhotos) return Uri.parse(place).takeIf { has(context, it) }
        val all = MediaStore.Files.getContentUri(MediaStore.VOLUME_EXTERNAL)
        return context.contentResolver.query(all, arrayOf(MediaStore.MediaColumns._ID), "${MediaStore.MediaColumns.DATA} = ?", arrayOf(place), null)
            ?.use { if (it.moveToFirst()) ContentUris.withAppendedId(all, it.getLong(0)) else null }
    }

    private fun has(context: Context, uri: Uri) = try {
        context.contentResolver.query(uri, arrayOf(MediaStore.MediaColumns._ID), null, null, null)?.use { it.moveToFirst() } == true
    } catch (error: SecurityException) {
        false
    }

    fun isThere(context: Context, file: ShownFile) = if (file.isInPhotos) find(context, file) != null else File(file.place!!).exists()

    private fun kind(context: Context, uri: Uri, file: ShownFile) = context.contentResolver.getType(uri)
        ?: MimeTypeMap.getSingleton().getMimeTypeFromExtension(file.name.substringAfterLast('.').lowercase()) ?: "application/octet-stream"

    fun share(window: Window, file: ShownFile) {
        val uri = find(window, file) ?: return window.render()
        val intent = Intent(Intent.ACTION_SEND).setType(kind(window, uri, file)).putExtra(Intent.EXTRA_STREAM, uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        intent.clipData = ClipData.newRawUri(null, uri)
        window.open(Intent.createChooser(intent, null))
    }

    /** A photo opens in the app for photos, and anything else is shown where it is. */
    fun open(window: Window, file: ShownFile) {
        if (!file.isInPhotos) return window.open(Intent(DownloadManager.ACTION_VIEW_DOWNLOADS))
        val uri = find(window, file) ?: return window.render()
        window.open(Intent(Intent.ACTION_VIEW).setDataAndType(uri, kind(window, uri, file)).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION))
    }
}
