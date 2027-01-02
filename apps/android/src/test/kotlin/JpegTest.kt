package us.hauken.bound

import java.awt.image.BufferedImage
import java.io.ByteArrayOutputStream
import javax.imageio.IIOImage
import javax.imageio.ImageIO
import javax.imageio.ImageWriteParam
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class JpegTest {
    private val picture = BufferedImage(320, 213, BufferedImage.TYPE_INT_RGB)

    private fun made(kind: String) = ByteArrayOutputStream().also { ImageIO.write(picture, kind, it) }.toByteArray()

    private fun progressive(): ByteArray {
        val out = ByteArrayOutputStream()
        val writer = ImageIO.getImageWritersByFormatName("jpeg").next()
        ImageIO.createImageOutputStream(out).use {
            writer.output = it
            writer.write(null, IIOImage(picture, null, null), writer.defaultWriteParam.apply { progressiveMode = ImageWriteParam.MODE_DEFAULT })
        }
        return out.toByteArray()
    }

    @Test
    fun saysHowLargeAPictureIs() {
        assertEquals(320 to 213, Jpeg.size(made("jpeg")))
        assertEquals(320 to 213, Jpeg.size(progressive()))
    }

    @Test
    fun takesNothingElse() {
        for (kind in listOf("png", "gif", "bmp")) assertNull(kind, Jpeg.size(made(kind)))
        // It begins like one, but isn't.
        assertNull(Jpeg.size(byteArrayOf(-1, -40, -1) + made("png")))
        // A part that says it has no length would never end.
        assertNull(Jpeg.size(byteArrayOf(-1, -40, -1, -32, 0, 0) + ByteArray(40)))
    }

    @Test
    fun takesNoPartOfOne() {
        val all = made("jpeg")
        val start = (0 until all.size - 1).first { all[it] == 0xff.toByte() && all[it + 1] == 0xc0.toByte() }
        for (length in 0..start + 8) assertNull("$length", Jpeg.size(all.copyOf(length)))
    }
}
