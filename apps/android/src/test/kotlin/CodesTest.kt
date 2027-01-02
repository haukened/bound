// Only from there can a test make a code that says something wrong.
package com.google.zxing.qrcode.encoder

import com.google.zxing.LuminanceSource
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.common.BitArray
import com.google.zxing.qrcode.QRCodeReader
import com.google.zxing.qrcode.decoder.ErrorCorrectionLevel
import com.google.zxing.qrcode.decoder.Version
import kotlin.random.Random
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import us.hauken.bound.read

class CodesTest {
    private val reader = QRCodeReader()
    private val random = Random(1)

    /** As a camera sees it. Some of the dots can be wrong. */
    private fun picture(code: ByteMatrix, wrong: Double = 0.0): PlanarYUVLuminanceSource {
        val size = (code.width + 8) * DOT
        val all = ByteArray(size * size) { 255.toByte() }
        for (y in 0 until code.height) for (x in 0 until code.width) {
            if ((code.get(x, y).toInt() == 1) == (random.nextDouble() < wrong)) continue
            for (down in 0 until DOT) for (right in 0 until DOT) all[((y + 4) * DOT + down) * size + (x + 4) * DOT + right] = 0
        }
        return PlanarYUVLuminanceSource(all, size, size, 0, 0, size, size, false)
    }

    private fun code(text: String) = Encoder.encode(text, ErrorCorrectionLevel.L).matrix

    /** A code that's whole, but with these bytes for what it says. */
    private fun saying(number: Int, bytes: (Int) -> ByteArray): ByteMatrix {
        val version = Version.getVersionForNumber(number)
        val blocks = version.getECBlocksForLevel(ErrorCorrectionLevel.L)
        val room = version.totalCodewords - blocks.totalECCodewords
        val bits = BitArray()
        for (byte in bytes(room)) bits.appendBits(byte.toInt() and 0xff, 8)
        val all = Encoder.interleaveWithECBytes(bits, version.totalCodewords, room, blocks.numBlocks)
        return ByteMatrix(version.dimensionForVersion, version.dimensionForVersion).also {
            MatrixUtil.buildMatrix(all, ErrorCorrectionLevel.L, version, random.nextInt(8), it)
        }
    }

    @Test
    fun readsACode() {
        val text = "bound:" + "AbC-_9".repeat(20)
        assertEquals(text, reader.read(picture(code(text))))
        assertEquals(text, reader.read(picture(code(text), 0.005)))
    }

    @Test
    fun nothingEscapesForADamagedCode() {
        val code = code("bound:" + "AbC-_9".repeat(20))
        for (number in 0 until 1000) reader.read(picture(code, number / 2000.0))
    }

    @Test
    fun nothingEscapesForACodeThatSaysAnything() {
        var read = 0
        for (number in 0 until 4000) if (reader.read(picture(saying(1 + number % 12) { random.nextBytes(it) })) != null) read++
        // Otherwise, it would only show that there was no code.
        assertTrue("$read", read > 100)
    }

    @Test
    fun nothingEscapesForNoise() {
        for (number in 0 until 200) reader.read(PlanarYUVLuminanceSource(random.nextBytes(200 * 200), 200, 200, 0, 0, 200, 200, false))
    }

    @Test
    fun nothingEscapesWhateverGoesWrong() {
        for (error in listOf(IllegalArgumentException(), ArrayIndexOutOfBoundsException(), NullPointerException())) {
            assertNull(reader.read(object : LuminanceSource(200, 200) {
                override fun getRow(y: Int, row: ByteArray?) = throw error
                override fun getMatrix() = throw error
            }))
        }
    }

    private companion object {
        const val DOT = 4
    }
}
