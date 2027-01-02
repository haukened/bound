package us.hauken.bound

import android.content.ContentProvider
import android.content.ContentValues
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import java.io.IOException
import java.util.concurrent.CountDownLatch
import kotlin.concurrent.thread

/** What another app may do to Bound when it shares something: never answer, or never stop. */
class Odd : ContentProvider() {
    override fun onCreate() = true
    override fun getType(uri: Uri) = "application/octet-stream"

    override fun query(uri: Uri, columns: Array<String>?, where: String?, values: Array<String>?, order: String?): MatrixCursor {
        if (uri.path == "/silent") CountDownLatch(1).await()
        return MatrixCursor(arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)).apply { addRow(arrayOf<Any>("Odd.bin", 0)) }
    }

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        val (from, to) = ParcelFileDescriptor.createPipe()
        thread {
            try {
                ParcelFileDescriptor.AutoCloseOutputStream(to).use { while (true) it.write(ByteArray(1 shl 16)) }
            } catch (_: IOException) {}
        }
        return from
    }

    override fun insert(uri: Uri, values: ContentValues?) = null
    override fun delete(uri: Uri, where: String?, values: Array<String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, where: String?, all: Array<String>?) = 0
}
