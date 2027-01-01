package us.hauken.bound

import android.content.ContentResolver
import android.content.Intent
import android.database.Cursor
import android.graphics.Bitmap
import android.net.Uri
import android.os.Build
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.util.Size
import android.view.View
import android.webkit.MimeTypeMap
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.util.concurrent.Executors
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Picked
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.Stage

/**
 * Gets files from Android's pickers and from other apps. They only lend them, and the engine wants a path, so there's a
 * copy of each until it's encrypted.
 */
class Picker {
    var window: Window? = null
    private val work = Executors.newSingleThreadExecutor()
    private val resolver get() = Bound.app.contentResolver
    private val folder get() = File(Bound.app.cacheDir, "picked")

    /** Who gets what's picked next, if that's clear already. */
    private var receiver: ByteArray? = null
    /** Each pick has its own, and only the last one counts. */
    private var number = 0
    @Volatile private var copied = 0L
    private var size = 0L
    /** What's copied waits here until the engine has opened its data. */
    private var ready: Act.Pick? = null
    private var isWithEngine = false
    var isPreparing = false
        private set
    val part get() = if (size > 0) copied.toDouble() / size else 0.0

    /** Has a button ask what to send. Before Android's picker opens, [then] hears of it. */
    fun offer(button: View, receiver: () -> ByteArray? = { null }, then: () -> Unit = {}) = button.setOnClickListener { ask(button, receiver(), then) }

    private fun ask(button: View, receiver: ByteArray?, then: () -> Unit) = button.menu(listOf("Photo", "File", "Folder")) {
        this.receiver = receiver
        then()
        window?.open(when (it) {
            0 -> photos()
            1 -> Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
            else -> Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
        }, if (it == 2) FOLDER else FILES)
    }

    private fun photos(): Intent {
        val own = Intent(MediaStore.ACTION_PICK_IMAGES)
        // Android 12 may not have it.
        if (Build.VERSION.SDK_INT >= 33 || own.resolveActivity(Bound.app.packageManager) != null) {
            return if (Build.VERSION.SDK_INT >= 33) own.putExtra(MediaStore.EXTRA_PICK_IMAGES_MAX, MediaStore.getPickImagesMaxLimit()) else own
        }
        return Intent(Intent.ACTION_GET_CONTENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*")
            .putExtra(Intent.EXTRA_MIME_TYPES, arrayOf("image/*", "video/*")).putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
    }

    fun takePicked(request: Int, intent: Intent) {
        val all = intent.clipData?.let { clip -> List(clip.itemCount) { clip.getItemAt(it).uri } } ?: listOfNotNull(intent.data)
        if (request == FOLDER) all.firstOrNull()?.let { take(listOf(Folder(it))) } else take(all.map(::One))
    }

    @Suppress("DEPRECATION")
    fun takeShared(intent: Intent) {
        val all: List<Uri?> = when (intent.action) {
            Intent.ACTION_SEND -> listOf(intent.getParcelableExtra(Intent.EXTRA_STREAM))
            Intent.ACTION_SEND_MULTIPLE -> intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
            else -> return
        }
        receiver = null
        // Anything else would be read with what Bound may open, and not with what the other app may.
        take(all.map { uri -> if (uri?.scheme == ContentResolver.SCHEME_CONTENT) One(uri) else null })
    }

    // Copying

    private sealed class Source(val uri: Uri)
    private class One(uri: Uri) : Source(uri)
    private class Folder(uri: Uri) : Source(uri)

    private class Stopped : IOException()

    private fun take(all: List<Source?>) {
        val mine = ++number
        val receiver = receiver
        copied = 0
        size = 0
        ready = null
        // Mostly it's there at once, and then another screen in between would only flicker.
        window?.window?.decorView?.postDelayed({ if (number == mine && !isDone) show(true) }, 400)
        isDone = false
        work.execute {
            val picked = try {
                folder.deleteRecursively()
                if (all.isEmpty() || null in all) throw IOException("There's nothing to read")
                size = all.sumOf { (it as? One)?.let { about(it.uri).second } ?: 0L }
                all.mapIndexed { place, source -> File(folder, "$place").let { it.mkdirs(); copy(source!!, it, mine) } }
            } catch (error: Exception) {
                if (error !is Stopped) Bound.note("Not picked", error)
                null
            }
            Bound.onScreen {
                if (number != mine) return@onScreen
                isDone = true
                show(false)
                if (picked == null) fail() else ready = Act.Pick(picked, receiver)
                look(Bound.shown)
            }
        }
    }

    private var isDone = true

    private fun show(isPreparing: Boolean) {
        if (this.isPreparing == isPreparing) return
        this.isPreparing = isPreparing
        window?.render()
    }

    private fun fail() {
        val isFull = size > folder.parentFile!!.usableSpace
        window?.ask(if (isFull) "Not sent, ${android.text.format.Formatter.formatShortFileSize(Bound.app, size)} needed" else "Not sent, file can't be read", null, null) {}
    }

    /** The owner doesn't want to send it after all. */
    fun stop() {
        number++
        isDone = true
        show(false)
        work.execute { folder.deleteRecursively() }
    }

    /** Hands over what's ready, and deletes the copies once they're encrypted or not wanted any more. */
    fun look(shown: Shown?) {
        if (shown == null || shown.stage == Stage.LOADING) return
        ready?.let {
            ready = null
            isWithEngine = true
            Bound.act(it)
            return
        }
        if (isWithEngine && shown.toSend != null) hasSeen = true
        if (isWithEngine && shown.toSend == null && !shown.isBusy && (hasSeen || shown.problem != null)) {
            isWithEngine = false
            hasSeen = false
            work.execute { folder.deleteRecursively() }
        }
    }

    private var hasSeen = false

    private fun copy(source: Source, to: File, mine: Int): Picked = when (source) {
        is One -> {
            val kind = resolver.getType(source.uri)
            val file = File(to, named(about(source.uri).first, kind))
            copy(source.uri, file, mine)
            Picked(file.path, if (kind?.startsWith("image/") == true || kind?.startsWith("video/") == true) thumbnail(source.uri) else null)
        }
        is Folder -> {
            val id = DocumentsContract.getTreeDocumentId(source.uri)
            val root = DocumentsContract.buildDocumentUriUsingTree(source.uri, id)
            val name = resolver.query(root, arrayOf(Document.COLUMN_DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null }
            val folder = File(to, named(name ?: "Folder", null))
            copyFolder(source.uri, id, folder, mine)
            Picked(folder.path, null)
        }
    }

    private fun copyFolder(tree: Uri, id: String, to: File, mine: Int) {
        if (!to.mkdir()) throw IOException("There are two with the same name")
        val columns = arrayOf(Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE)
        val inside = mutableListOf<Triple<String, String, String>>()
        (resolver.query(DocumentsContract.buildChildDocumentsUriUsingTree(tree, id), columns, null, null, null) ?: throw IOException("It can't be listed")).use {
            while (it.moveToNext()) inside += Triple(it.getString(0), it.getString(1), it.getString(2))
        }
        for ((child, name, kind) in inside) {
            val place = File(to, named(name, null))
            if (kind == Document.MIME_TYPE_DIR) copyFolder(tree, child, place, mine) else copy(DocumentsContract.buildDocumentUriUsingTree(tree, child), place, mine)
        }
    }

    private fun copy(from: Uri, to: File, mine: Int) {
        val input = resolver.openInputStream(from) ?: throw IOException("It can't be opened")
        input.use {
            to.outputStream().use { output ->
                val piece = ByteArray(1 shl 18)
                while (true) {
                    if (number != mine) throw Stopped()
                    val count = input.read(piece)
                    if (count < 0) break
                    output.write(piece, 0, count)
                    copied += count
                }
            }
        }
    }

    /** What another app calls it, and how large it says that it is. */
    private fun about(uri: Uri): Pair<String?, Long> {
        fun <T> Cursor.at(column: String, get: (Int) -> T) = getColumnIndex(column).takeIf { it >= 0 && !isNull(it) }?.let(get)
        return resolver.query(uri, null, null, null, null)?.use {
            if (it.moveToFirst()) it.at(OpenableColumns.DISPLAY_NAME, it::getString) to (it.at(OpenableColumns.SIZE, it::getLong) ?: 0L) else null
        } ?: (null to 0L)
    }

    /** The name comes from another app, so it must not lead to another folder. */
    private fun named(name: String?, kind: String?): String {
        val plain = name?.replace('/', '_')?.replace("\u0000", "")?.takeIf { it.isNotBlank() && it != "." && it != ".." }
        return plain ?: ("File" + (MimeTypeMap.getSingleton().getExtensionFromMimeType(kind)?.let { ".$it" } ?: ""))
    }

    /** A small JPEG, made from the pixels alone, so it has no place or anything else that the original says about itself. */
    private fun thumbnail(uri: Uri): ByteArray? = try {
        val picture = resolver.loadThumbnail(uri, Size(320, 320), null)
        listOf(70, 40, 10).firstNotNullOfOrNull { quality ->
            ByteArrayOutputStream().apply { picture.compress(Bitmap.CompressFormat.JPEG, quality, this) }.toByteArray().takeIf { it.size <= 64 * 1024 }
        }
    } catch (error: Exception) {
        // A file can go without one.
        null
    }

    private companion object {
        const val FILES = 1
        const val FOLDER = 2
    }
}
