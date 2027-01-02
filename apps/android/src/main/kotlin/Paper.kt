package us.hauken.bound

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.pdf.PdfDocument
import android.os.Bundle
import android.os.CancellationSignal
import android.os.ParcelFileDescriptor
import android.print.PageRange
import android.print.PrintAttributes
import android.print.PrintDocumentAdapter
import android.print.PrintDocumentInfo
import android.print.PrintManager
import android.text.StaticLayout
import android.text.TextPaint
import java.io.FileOutputStream
import java.io.IOException
import kotlin.math.min

/** Pages to print. They're always black on white, and only Android's window for printing gets them. */
object Paper {
    fun printKey(window: Window, words: List<String>, identity: String) =
        print(window, "Bound recovery key", "Anyone with these words can control your devices in Bound. Keep this page somewhere safe.", identity) { sheet ->
            val top = sheet.y
            words.chunked(8).forEachIndexed { column, some ->
                sheet.y = top
                some.forEachIndexed { row, word ->
                    sheet.line("${column * 8 + row + 1}", 18f, 400, 54f + column * 170, 28f)
                    sheet.line(word, 18f, 600, 90f + column * 170)
                    sheet.y += 33
                }
            }
        }

    /** The words alone don't say where the relay is. */
    fun printRelay(window: Window, address: String, identity: String) =
        print(window, "Bound relay", "If you lose all your devices, you need this address and your recovery key. Keep both somewhere safe.", identity) {
            it.text(address, 18f, 600)
        }

    /** A page that fits both A4 and US Letter. */
    private class Sheet(val canvas: Canvas) {
        var y = 54f

        private fun paint(size: Float, weight: Int, font: Typeface = Typeface.DEFAULT) = TextPaint(TextPaint.ANTI_ALIAS_FLAG).apply {
            color = Color.BLACK
            textSize = size
            typeface = Typeface.create(font, weight, false)
        }

        /** @param ends where the text ends, from [x], if it's against the right. */
        fun line(text: String, size: Float, weight: Int, x: Float, ends: Float? = null) {
            val paint = paint(size, weight)
            canvas.drawText(text, if (ends == null) x else x + ends - paint.measureText(text), y + size, paint)
        }

        fun text(text: String, size: Float, weight: Int = 400, font: Typeface = Typeface.DEFAULT) {
            val made = StaticLayout.Builder.obtain(text, 0, text.length, paint(size, weight, font), WIDTH - 108).build()
            canvas.save()
            canvas.translate(54f, y)
            made.draw(canvas)
            canvas.restore()
            y += made.height
        }
    }

    private const val WIDTH = 595
    private const val HEIGHT = 792

    private fun print(window: Window, title: String, detail: String, identity: String, content: (Sheet) -> Unit) {
        val adapter = object : PrintDocumentAdapter() {
            private var media = PrintAttributes.MediaSize.ISO_A4

            override fun onLayout(old: PrintAttributes?, new: PrintAttributes, cancel: CancellationSignal?, done: LayoutResultCallback, extras: Bundle?) {
                media = new.mediaSize ?: media
                done.onLayoutFinished(PrintDocumentInfo.Builder("$title.pdf").setContentType(PrintDocumentInfo.CONTENT_TYPE_DOCUMENT).setPageCount(1).build(), old != new)
            }

            override fun onWrite(pages: Array<PageRange>, to: ParcelFileDescriptor, cancel: CancellationSignal?, done: WriteResultCallback) {
                val paper = PdfDocument()
                // In points, of which an inch has 72.
                val (width, height) = media.widthMils * 72 / 1000 to media.heightMils * 72 / 1000
                val page = paper.startPage(PdfDocument.PageInfo.Builder(width, height, 1).create())
                val scale = min(width / WIDTH.toFloat(), height / HEIGHT.toFloat())
                page.canvas.scale(scale, scale)
                Sheet(page.canvas).run {
                    text(title, 28f, 700)
                    y += 24
                    text(detail, 14f)
                    y += 24
                    content(this)
                    y += 24
                    text("Identity ID", 12f)
                    y += 4
                    text(identity, 12f, font = Typeface.MONOSPACE)
                }
                paper.finishPage(page)
                try {
                    FileOutputStream(to.fileDescriptor).use { paper.writeTo(it) }
                    done.onWriteFinished(arrayOf(PageRange.ALL_PAGES))
                } catch (error: IOException) {
                    Bound.note("Not printed", error)
                    done.onWriteFailed(null)
                } finally {
                    paper.close()
                }
            }
        }
        try {
            (window.getSystemService(Context.PRINT_SERVICE) as PrintManager).print(title, adapter, null)
        } catch (error: RuntimeException) {
            // Some devices can't print.
            Bound.note("Not printed", error)
            window.ask("Not printed", null, null) {}
        }
    }
}
