package us.hauken.bound

import android.content.ContentResolver
import android.content.Intent
import android.database.Cursor
import android.graphics.Bitmap
import android.net.Uri
import android.os.Build
import android.os.Parcelable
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
import java.util.UUID
import kotlin.concurrent.thread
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
    /** Only the last one counts. */
    private var last: Taking? = null
    /** What's copied waits here until the engine has opened its data. */
    private var ready: Act.Pick? = null
    private var isWithEngine = false
    /** What the engine had before it got this one. */
    private var before: UInt? = null
    /** The owner changed their mind while the engine was looking at them. */
    private var isUnwanted = false
    var isPreparing = false
        private set
    val part get() = last?.run { if (size > 0) copied.toDouble() / size else 0.0 } ?: 0.0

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
        if (request == FOLDER) all.firstOrNull()?.let { take(listOf(lent(it)?.let(::Folder))) } else take(all.map { lent(it)?.let(::One) })
    }

    /** What's in [intent] is up to another app, also whether it's an address at all. */
    @Suppress("DEPRECATION")
    fun takeShared(intent: Intent) {
        val all: List<Any?> = when (intent.action) {
            Intent.ACTION_SEND -> listOf(intent.getParcelableExtra<Parcelable>(Intent.EXTRA_STREAM))
            Intent.ACTION_SEND_MULTIPLE -> intent.getParcelableArrayListExtra<Parcelable>(Intent.EXTRA_STREAM).orEmpty()
            else -> return
        }
        receiver = null
        take(all.map { lent(it)?.let(::One) })
    }

    /** Only what another app has: anything else would be read with what Bound may open, and not with what the other app may. */
    private fun lent(from: Any?) =
        (from as? Uri)?.takeIf { it.scheme == ContentResolver.SCHEME_CONTENT && it.authority?.substringAfterLast('@')?.startsWith(Bound.app.packageName) == false }

    // Copying

    private sealed class Source(val uri: Uri)
    private class One(uri: Uri) : Source(uri)
    private class Folder(uri: Uri) : Source(uri)

    private class Stopped : IOException()

    /** Files that are being copied, each to a folder of its own. */
    private class Taking {
        val folders = mutableListOf<File>()
        @Volatile var copied = 0L
        @Volatile var size = 0L
        /** How much space is needed on top of what's there. */
        @Volatile var missing = 0L
        @Volatile var isFull = false
        @Volatile var isWanted = true
        var isDone = false

        fun newFolder() = File(folder, UUID.randomUUID().toString()).also { if (!it.mkdirs()) throw IOException("There's no folder for it"); folders += it }

        fun delete() = folders.forEach { it.deleteRecursively() }
    }

    private fun take(all: List<Source?>) {
        val mine = Taking()
        val receiver = receiver
        drop()
        last = mine
        // Mostly it's there at once, and then another screen in between would only flicker.
        window?.window?.decorView?.postDelayed({ if (last === mine && !mine.isDone) show(true) }, 400)
        // Another app may never answer. Then only this thread waits for it, and none that comes after.
        thread(isDaemon = true) {
            val picked = try {
                if (all.isEmpty() || null in all) throw IOException("There's nothing to read")
                val found = all.map { find(it!!, mine.newFolder()) }
                mine.size = found.sumOf { one -> one.parts.sumOf { it.size } }
                // There's a moment with both the copy and what the engine makes of it.
                mine.missing = (mine.size * 2 + SPARE - folder.usableSpace).coerceAtLeast(0)
                if (mine.missing > 0) throw IOException("There's too little space")
                for (part in found.flatMap { it.parts }) copy(part, mine)
                found.map { it.picked }
            } catch (error: Exception) {
                if (error !is Stopped) Bound.note("Not picked", error)
                if ((error.cause as? ErrnoException)?.errno == OsConstants.ENOSPC) mine.isFull = true
                mine.delete()
                null
            }
            Bound.onScreen {
                if (!mine.isWanted) {
                    thread { mine.delete() }
                    return@onScreen
                }
                mine.isDone = true
                if (picked == null) {
                    show(false)
                    fail(mine)
                } else {
                    // It still says that it's preparing until the engine has looked at them.
                    ready = Act.Pick(picked, receiver)
                }
                look(Bound.shown)
            }
        }
    }

    private fun show(isPreparing: Boolean) {
        if (this.isPreparing == isPreparing) return
        this.isPreparing = isPreparing
        window?.render()
    }

    private fun fail(one: Taking) {
        val title = when {
            one.missing > 0 -> "Not sent, ${Formatter.formatShortFileSize(Bound.app, one.missing)} needed"
            // The other app didn't say how much there is.
            one.isFull -> "Not sent, storage full"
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
        drop()
        show(false)
    }

    /** Forgets the last one, unless the engine has it already. */
    private fun drop() {
        val one = last ?: return
        one.isWanted = false
        if (ready != null) thread { one.delete() }
        last = null
        ready = null
    }

    /** Hands over what's ready. From then on, the engine deletes the copies once it doesn't need them anymore. */
    fun look(shown: Shown?) {
        if (shown == null || shown.stage == Stage.LOADING) return
        if (isWithEngine) {
            val isThere = shown.toSend != null && shown.toSend?.pick != before
            if (!isThere && (shown.problem == null || shown.isBusy)) return
            isWithEngine = false
            if (isThere && isUnwanted) Bound.act(Act.Unpick)
            show(isPreparing && last?.isDone == false)
        }
        // A problem from before could pass for this one's.
        if (shown.problem == null) ready?.let {
            ready = null
            isWithEngine = true
            isUnwanted = false
            before = shown.toSend?.pick
            Bound.act(it)
        }
    }

    /** One file to copy. */
    private class Part(val from: Uri, val to: File, val size: Long)
    private class Found(val picked: Picked, val parts: List<Part>)

    /** Finds all of it, and makes the folders for it. */
    private fun find(source: Source, to: File): Found = when (source) {
        is One -> {
            val kind = resolver.getType(source.uri)
            val (name, size) = about(source.uri)
            val file = File(to, named(name, kind))
            val hasPicture = kind?.startsWith("image/") == true || kind?.startsWith("video/") == true
            Found(Picked(file.path, if (hasPicture) thumbnail(source.uri) else null, to.path), listOf(Part(source.uri, file, if (size > 0) size else measure(source.uri))))
        }
        is Folder -> {
            val id = DocumentsContract.getTreeDocumentId(source.uri)
            val root = DocumentsContract.buildDocumentUriUsingTree(source.uri, id)
            val name = resolver.query(root, arrayOf(Document.COLUMN_DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null }
            val folder = File(to, named(name ?: "Folder", null))
            Found(Picked(folder.path, null, to.path), mutableListOf<Part>().also { findInside(source.uri, id, folder, it) })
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

    private fun copy(part: Part, mine: Taking) {
        // Two with the same name would become one.
        if (!part.to.createNewFile()) throw IOException("There are two with the same name")
        val input = resolver.openInputStream(part.from) ?: throw IOException("It can't be opened")
        input.use {
            part.to.outputStream().use { output ->
                val piece = ByteArray(1 shl 18)
                var looked = 0L
                while (true) {
                    if (!mine.isWanted) throw Stopped()
                    // The other app may have said less than there is. The engine needs as much again.
                    if (mine.copied - looked >= STEP) {
                        looked = mine.copied
                        if (folder.usableSpace < mine.copied + SPARE) {
                            mine.isFull = true
                            throw IOException("There's too little space")
                        }
                    }
                    val count = input.read(piece)
                    if (count < 0) break
                    output.write(piece, 0, count)
                    mine.copied += count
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
        /** How much is copied before it looks again whether there's space. */
        private const val STEP = 16L shl 20
        /** Not with the caches, which Android may empty before it's sent. */
        private val folder by lazy { File(Bound.app.noBackupFilesDir, "picked").apply { mkdirs() } }

        /** Android may have closed Bound before the engine could delete them. What's picked from now on isn't among these. */
        fun clear() = folder.listFiles()?.takeIf { it.isNotEmpty() }?.let { old -> thread { old.forEach { it.deleteRecursively() } } }
    }
}
