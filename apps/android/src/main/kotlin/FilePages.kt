package us.hauken.bound

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Outline
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewOutlineProvider
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams
import java.io.File
import java.util.concurrent.Executors
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Shown
import us.hauken.bound.engine.ShownFile

/** Tells a file from the others. One that was sent to this same phone would be there twice. */
val ShownFile.key get() = id.toHexString() + isSending

/** What a file looks like: its picture, or an icon for its kind. */
class Picture(context: Context, private val size: Int) : ImageView(context) {
    private var shown: Any? = null

    init {
        layoutParams = LayoutParams(context.dp(size), context.dp(size))
        outlineProvider = object : ViewOutlineProvider() {
            override fun getOutline(view: View, outline: Outline) = outline.setRoundRect(0, 0, view.width, view.height, context.dp(Space.CORNER.toFloat()))
        }
        clipToOutline = true
        hide()
    }

    /** @param jpeg where the picture is, or the picture itself. */
    fun show(jpeg: Any?, isFolder: Boolean) {
        val wanted = jpeg ?: isFolder
        if (wanted == shown || wanted is ByteArray && wanted.contentEquals(shown as? ByteArray)) return
        shown = wanted
        showIcon(isFolder)
        if (jpeg != null) Pictures.open(jpeg, context.dp(size)) { if (shown == wanted && it != null) showPicture(it) }
    }

    private fun showIcon(isFolder: Boolean) {
        scaleType = ScaleType.FIT_CENTER
        context.dp(size * 0.3f).toInt().let { setPadding(it, it, it, it) }
        background = context.outlined(Tint.SOFT)
        imageTintList = android.content.res.ColorStateList.valueOf(context.color(Tint.TEXT))
        setImageResource(if (isFolder) R.drawable.folder else R.drawable.file)
    }

    private fun showPicture(picture: Bitmap) {
        scaleType = ScaleType.CENTER_CROP
        setPadding(0, 0, 0, 0)
        imageTintList = null
        setImageBitmap(picture)
    }
}

/** Reads a JPEG's own words about itself, so that Android's decoders never see anything else. */
object Jpeg {
    /** How wide and high it is, or nothing if it's no JPEG or a part is missing before that. */
    fun size(all: ByteArray): Pair<Int, Int>? {
        fun at(place: Int) = all[place].toInt() and 0xff
        fun two(place: Int) = at(place) shl 8 or at(place + 1)
        if (all.size < 4 || two(0) != 0xffd8) return null
        var place = 2
        // Each part starts with its kind and its length. The one with the size comes before the picture itself.
        while (place + 9 <= all.size) {
            val kind = two(place)
            when (kind) {
                // The three ways that cameras and Bound write it. The others are rare, and so is the code that reads them.
                0xffc0, 0xffc1, 0xffc2 -> return two(place + 7) to two(place + 5)
                !in 0xffc4..0xfffe, in 0xffd0..0xffda -> return null
            }
            place += 2 + two(place + 2).also { if (it < 2) return null }
        }
        return null
    }
}

object Pictures {
    private val work = Executors.newSingleThreadExecutor()

    /** It may come from another device, so it's opened only as what it should be, and never large. */
    fun open(jpeg: Any, size: Int, then: (Bitmap?) -> Unit) = work.execute {
        val picture = try {
            val all = jpeg as? ByteArray ?: File(jpeg as String).readBytes()
            Jpeg.size(all)?.takeIf { (width, height) -> minOf(width, height) > 0 && maxOf(width, height) <= 2048 }?.let { (width, height) ->
                BitmapFactory.decodeByteArray(all, 0, all.size, BitmapFactory.Options().apply { inSampleSize = (minOf(width, height) / size).coerceAtLeast(1) })
            }
        } catch (error: java.io.IOException) {
            // Without a picture, the icon stays.
            null
        }
        Bound.onScreen { then(picture) }
    }
}

/** One file in a list: its name, where it is, and the device. It opens the file's own screen. */
class FileRow(private val window: Window, file: ShownFile, private val saysAll: Boolean = true) : LinearLayout(window) {
    /** Then the name gets several lines, and the device is below it. */
    private val isTight = resources.configuration.run { fontScale >= 1.5f || screenWidthDp < 360 }
    private val picture = Picture(window, 40)
    private val name = window.text(file.name, Type.STRONG).apply {
        maxLines = if (isTight) 3 else 1
        ellipsize = if (isTight) TextUtils.TruncateAt.END else TextUtils.TruncateAt.MIDDLE
    }
    private val status = window.text(null, Type.SECONDARY)
    private val other = window.text(null, Type.SECONDARY)
    private val progress = Progress(window, 6)

    init {
        gravity = Gravity.CENTER_VERTICAL
        minimumHeight = window.dp(Space.ROW)
        pad(Space.MEDIUM, Space.SMALL)
        spaced(Space.MEDIUM)
        val texts = window.stack(Space.TINY, name, status)
        if (isTight) texts.addView(other)
        texts.addView(progress, LayoutParams(FILL, WRAP))
        addView(picture)
        addView(texts, LayoutParams(0, WRAP, 1f))
        if (!isTight) {
            // A long name leaves room for the file's.
            other.maxLines = 1
            other.maxWidth = window.dp(112)
            other.ellipsize = TextUtils.TruncateAt.MIDDLE
            addView(other)
        }
        for (part in 0 until childCount) getChildAt(part).hide()
        background = window.touchable(null)
        isFocusable = true
        setOnClickListener { window.go(Where.FILE, file.id.toHexString(), file.isSending) }
        accessibilityDelegate = Named(android.widget.Button::class.java)
    }

    fun show(file: ShownFile) {
        picture.show(file.thumbnail, file.isFolder)
        name.show(file.name)
        status.style(if (file.hasFailed) Type.PROBLEM else Type.SECONDARY)
        status.show(if (saysAll) file.status else "${file.other}, ${file.status}")
        other.show(file.other.takeIf { saysAll })
        progress.show(file.moved?.part)
        val spoken = "${file.name}, ${status.text}" + if (saysAll) ", ${file.other}" else ""
        if (contentDescription != spoken) contentDescription = spoken
    }

    companion object {
        fun many(window: Window) = Many<ShownFile>(window.card(), { it.key }) { file -> FileRow(window, file).let { it to it::show } }
    }
}

/** A file that waits for an answer, with the two answers below. */
class WaitingFile(window: Window, file: ShownFile) {
    private val row = FileRow(window, file, saysAll = false)
    private val decline = window.button("Decline", Kind.SOFT) { window.act(Act.Decline(file.id)) }
    private val save = window.button("Save", Kind.SOFT) { window.act(Act.Save(file.id)) }
    val root = window.card(row, SideBySide(window, decline, save).apply { pad(Space.MEDIUM, 0, Space.MEDIUM) })

    init {
        decline.contentDescription = "Decline ${file.name}"
        save.contentDescription = "Save ${file.name}"
    }

    fun show(file: ShownFile) = row.show(file)
}

/** One file, and what can be done about it. */
class FilePage(window: Window, private val id: String, private val isSending: Boolean) : Page(window) {
    private val picture = Picture(window, 160)
    private val name = window.text(null, Type.STRONG)
    private val way = window.text(null, Type.SECONDARY)
    private val progress = Progress(window, 8)
    private val moved = window.text(null, Type.SECONDARY).apply { fontFeatureSettings = "tnum" }
    private val movement = window.stack(Space.SMALL, progress, moved)
    private val detail = window.text(null)
    private val place = window.text(null)
    private var file: ShownFile? = null

    private val now = addButton("", Kind.MAIN) { window.act(Act.GoNow(file!!.id)) }
    private val again = addButton("Send again", Kind.MAIN) {}.also { window.picker.offer(it, { file?.sendAgainTo }) }
    private val retry = addButton("Retry", Kind.MAIN) { window.act(Act.Retry(file!!.id)) }
    private val save = addButton("Save", Kind.MAIN) { window.act(Act.Save(file!!.id)) }
    private val decline = addButton("Decline") { window.act(Act.Decline(file!!.id)) }
    private val share = addButton("Share", Kind.MAIN) { Saved.share(window, file!!) }
    private val open = addButton("Open") { Saved.open(window, file!!) }
    private val preview = addButton("Show preview") { window.act(Act.Preview(file!!.id, true)) }
    private val cancelButton = addButton("Cancel") { window.act(Act.Cancel(file!!.id)) }

    init {
        add(picture, window.stack(Space.TINY, name, way).apply { isScreenReaderFocusable = true }, movement, detail, place)
        progress.contentDescription = "Progress"
    }

    override fun show(shown: Shown) {
        val file = shown.home?.files?.find { it.isSending == isSending && it.id.toHexString() == id } ?: return
        this.file = file
        showTitle(file.status)
        // One from a person may be anything, so it's covered until the owner asks for it.
        picture.show(file.preview ?: file.thumbnail, file.isFolder)
        if (file.preview != null) {
            picture.contentDescription = "Preview"
            picture.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_YES
        }
        name.show(file.name)
        way.show(file.way)
        movement.isThere = file.moved != null
        progress.show(file.moved?.part)
        moved.show(file.moved?.text)
        detail.show(file.detail)
        val isHere = file.place != null && Saved.isThere(window, file)
        place.show(if (file.place == null) null else if (file.isInPhotos) "Saved in Photos" else "Saved in Downloads")
        now.isThere = file.canGoNow
        now.text = if (file.isSending) "Send now" else "Receive now"
        again.isThere = file.sendAgainTo != null
        retry.isThere = file.canRetry
        save.isThere = file.asks
        decline.isThere = file.asks
        share.isThere = isHere && !file.isFolder
        open.isThere = isHere
        open.text = if (file.isInPhotos) "Open" else "Open Downloads"
        preview.isThere = file.hasPreview && file.preview == null
        cancelButton.isThere = file.canCancel
    }

    /** It's covered again the next time. */
    override fun left() { file?.takeIf { it.preview != null }?.let { window.act(Act.Preview(it.id, false)) } }
}
