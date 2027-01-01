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
import android.system.ErrnoException
import android.system.OsConstants
import android.text.format.Formatter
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
    private val resolver get() = Bound.app.contentResolver

    /** Who gets what's picked next, if that's clear already. */
    private var receiver: ByteArray? = null
    /** Each pick has its own, and only the last one counts. */
    private var number = 0
    @Volatile private var copied = 0L
    @Volatile private var size = 0L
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
        missing = 0
        isFull = false
        ready = null
        // Mostly it's there at once, and then another screen in between would only flicker.
        window?.window?.decorView?.postDelayed({ if (number == mine && !isDone) show(true) }, 400)
        isDone = false
        work.execute {
            val picked = try {
                folder.deleteRecursively()
                if (all.isEmpty() || null in all) throw IOException("There's nothing to read")
                val found = all.mapIndexed { place, source -> find(source!!, File(folder, "$place")) }
                size = found.sumOf { one -> one.parts.sumOf { it.size } }
                // There's a moment with both the copy and what the engine makes of it.
                missing = (size * 2 + SPARE - folder.parentFile!!.usableSpace).coerceAtLeast(0)
                if (missing > 0) throw IOException("There's too little space")
                for (part in found.flatMap { it.parts }) copy(part, mine)
                found.map { it.picked }
            } catch (error: Exception) {
                if (error !is Stopped) Bound.note("Not picked", error)
                isFull = (error.cause as? ErrnoException)?.errno == OsConstants.ENOSPC
                folder.deleteRecursively()
                null
            }
            Bound.onScreen {
                if (number != mine) return@onScreen
                isDone = true
                if (picked == null) {
                    show(false)
                    fail()
                } else {
                    // It still says that it's preparing until the engine has looked at them.
                    ready = Act.Pick(picked, receiver)
                }
                look(Bound.shown)
            }
        }
    }

    private var isDone = true
    /** How much space is needed on top of what's there. */
    @Volatile private var missing = 0L
    @Volatile private var isFull = false

    private fun show(isPreparing: Boolean) {
        if (this.isPreparing == isPreparing) return
        this.isPreparing = isPreparing
        window?.render()
    }

    private fun fail() {
        val title = when {
            missing > 0 -> "Not sent, ${Formatter.formatShortFileSize(Bound.app, missing)} needed"
            // The other app didn't say how much there is.
            isFull -> "Not sent, storage full"
            else -> "Not sent, file can't be read"
        }
        window?.ask(title, null, null) {}
    }

    /** The owner doesn't want to send it after all. */
    fun stop() {
        if (isWithEngine) {
            isUnwanted = true
            return
        }
        number++
        isDone = true
        ready = null
        show(false)
        clear()
    }

    /** Hands over what's ready, and deletes the copies once they're encrypted or not wanted anymore. */
    fun look(shown: Shown?) {
        if (shown == null || shown.stage == Stage.LOADING) return
        ready?.let {
            // One from before could pass for this one's.
            if (shown.problem != null) return
            ready = null
            isWithEngine = true
            Bound.act(it)
            return
        }
        if (isWithEngine && shown.toSend != null) {
            hasSeen = true
            if (isUnwanted) Bound.act(Act.Unpick) else show(false)
        }
        if (isWithEngine && shown.toSend == null && !shown.isBusy && (hasSeen || shown.problem != null)) {
            isWithEngine = false
            hasSeen = false
            isUnwanted = false
            show(false)
            clear()
        }
    }

    private var hasSeen = false
    /** The owner changed their mind while the engine was looking at them. */
    private var isUnwanted = false

    /** One file to copy. */
    private class Part(val from: Uri, val to: File, val size: Long)
    private class Found(val picked: Picked, val parts: List<Part>)

    /** Finds all of it, and makes the folders for it. */
    private fun find(source: Source, to: File): Found {
        to.mkdirs()
        return when (source) {
            is One -> {
                val kind = resolver.getType(source.uri)
                val (name, size) = about(source.uri)
                val file = File(to, named(name, kind))
                val hasPicture = kind?.startsWith("image/") == true || kind?.startsWith("video/") == true
                Found(Picked(file.path, if (hasPicture) thumbnail(source.uri) else null), listOf(Part(source.uri, file, if (size > 0) size else measure(source.uri))))
            }
            is Folder -> {
                val id = DocumentsContract.getTreeDocumentId(source.uri)
                val root = DocumentsContract.buildDocumentUriUsingTree(source.uri, id)
                val name = resolver.query(root, arrayOf(Document.COLUMN_DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null }
                val folder = File(to, named(name ?: "Folder", null))
                Found(Picked(folder.path, null), mutableListOf<Part>().also { findInside(source.uri, id, folder, it) })
            }
        }
    }

    private fun findInside(tree: Uri, id: String, to: File, parts: MutableList<Part>) {
        if (!to.mkdir()) throw IOException("There are two with the same name")
        val columns = arrayOf(Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE, Document.COLUMN_SIZE)
        val folders = mutableListOf<Pair<String, File>>()
        (resolver.query(DocumentsContract.buildChildDocumentsUriUsingTree(tree, id), columns, null, null, null) ?: throw IOException("It can't be listed")).use {
            while (it.moveToNext()) {
                val place = File(to, named(it.getString(1), null))
                if (it.getString(2) == Document.MIME_TYPE_DIR) folders += it.getString(0) to place
                else parts += Part(DocumentsContract.buildDocumentUriUsingTree(tree, it.getString(0)), place, it.getLong(3))
            }
        }
        for ((child, place) in folders) findInside(tree, child, place, parts)
    }

    private fun copy(part: Part, mine: Int) {
        // Two with the same name would become one.
        if (!part.to.createNewFile()) throw IOException("There are two with the same name")
        val input = resolver.openInputStream(part.from) ?: throw IOException("It can't be opened")
        input.use {
            part.to.outputStream().use { output ->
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

    /** The photo library says 0 for what it hasn't looked at yet. */
    private fun measure(uri: Uri): Long = try {
        resolver.openFileDescriptor(uri, "r")?.use { it.statSize.coerceAtLeast(0) } ?: 0
    } catch (error: IOException) {
        // Copying will say so too.
        0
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

    companion object {
        private const val FILES = 1
        private const val FOLDER = 2
        /** For what the encryption adds. */
        private const val SPARE = 2L shl 20
        /** One for the whole app, as the folder is. */
        private val work = Executors.newSingleThreadExecutor()
        /** Not with the caches, which Android may empty before it's sent. */
        private val folder get() = File(Bound.app.noBackupFilesDir, "picked")

        /** Android may have closed Bound before it could delete them. */
        fun clear() = work.execute { folder.deleteRecursively() }
    }
}
