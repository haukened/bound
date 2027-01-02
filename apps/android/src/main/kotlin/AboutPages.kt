package us.hauken.bound

import android.content.ClipData
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Intent
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import java.io.File
import java.io.FileNotFoundException
import java.util.concurrent.Executors
import us.hauken.bound.engine.Shown

// Long texts that Settings opens.

/** A screen with so much text that all of it at once would take much memory. More comes as the owner gets near the end. */
abstract class LongPage(window: Window, title: String, private val space: Int) : Page(window, title) {
    private var texts = listOf<Pair<String, Type>>()
    private val all = window.stack(space)

    /** Goes below what's there already. Reads the texts on another thread. */
    protected fun fill(read: () -> List<Pair<String, Type>>) {
        add(all)
        work.execute {
            val read = try { read() } catch (error: java.io.IOException) { Bound.note("Nothing to read", error); return@execute }
            Bound.onScreen {
                texts = read
                nearsEnd()
            }
        }
    }

    override fun nearsEnd() {
        val now = texts.take(STEP)
        texts = texts.drop(STEP)
        for ((text, type) in now) all.addView(window.text(text, type).apply { transformationMethod = null; setTextIsSelectable(true) })
    }

    private companion object {
        const val STEP = 60
        val work = Executors.newSingleThreadExecutor()
    }
}

/** What Bound is made of. `scripts/licenses.py` writes the file. */
class LicensesPage(window: Window) : LongPage(window, "Licenses", Space.SMALL) {
    init {
        add(
            window.text("Bound is free software under the GNU Affero General Public License 3.0. It comes without any warranty."),
            window.button("Source and license") { window.openPage("https://github.com/haukened/bound") },
            window.text("It includes these libraries."),
        )
        fill {
            val files = listOf("Licenses.txt") + listOf("Google.txt").filter { BuildConfig.FLAVOR == "google" }
            val all = files.joinToString("\n" + "-".repeat(40) + "\n\n") { file -> window.assets.open(file).bufferedReader().use { it.readText() } }
            // Its first paragraph names what it's for.
            all.split("\n" + "-".repeat(40) + "\n\n").flatMap { license ->
                // Its lines are as long as on paper.
                license.split("\n\n").map { it.trim().replace(Regex("\n *"), " ") }.filter { it != "" }.mapIndexed { place, text -> text to if (place == 0) Type.GROUP else Type.SECONDARY }
            }
        }
    }
}

/** All of the log, before any of it leaves this phone. */
class DebugLogPage(window: Window, file: String) : LongPage(window, "Log", Space.TINY) {
    init {
        add(window.text("It has no names, files or addresses. Anyone can read it once it's in a public report."))
        addButton("Share", Kind.MAIN, ::share)
        fill { File(file).readLines().map { it to Type.LOG } }
    }

    private fun share() {
        val uri = Uri.parse("content://${window.packageName}.log/log")
        val intent = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_STREAM, uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        intent.clipData = ClipData.newRawUri(null, uri)
        window.open(Intent.createChooser(intent, null))
    }
}

/** Lets the app that the owner shares the log with read it, and nothing else. */
class LogProvider : ContentProvider() {
    private val file get() = Bound.shown?.choices?.log?.let(::File) ?: throw FileNotFoundException()

    override fun onCreate() = true
    override fun getType(uri: Uri) = "text/plain"

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor = ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)

    override fun query(uri: Uri, wanted: Array<String>?, where: String?, values: Array<String>?, order: String?) =
        MatrixCursor(wanted ?: arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)).apply {
            addRow(columnNames.map { if (it == OpenableColumns.DISPLAY_NAME) file.name else if (it == OpenableColumns.SIZE) file.length() else null })
        }

    override fun insert(uri: Uri, values: ContentValues?) = null
    override fun delete(uri: Uri, where: String?, values: Array<String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, where: String?, more: Array<String>?) = 0
}
