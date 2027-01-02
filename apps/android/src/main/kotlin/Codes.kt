package us.hauken.bound

import com.google.zxing.BinaryBitmap
import com.google.zxing.LuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader

/**
 * What the code in a picture says, or nothing if there's none. Anybody can hold anything in front of the camera, so
 * it doesn't matter which error ZXing ends with. What was seen goes to no log.
 */
fun QRCodeReader.read(seen: LuminanceSource): String? = try {
    decode(BinaryBitmap(HybridBinarizer(seen))).text
} catch (_: ReaderException) {
    null
} catch (_: RuntimeException) {
    null
}
