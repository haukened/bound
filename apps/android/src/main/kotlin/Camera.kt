package us.hauken.bound

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Color
import android.graphics.ImageFormat
import android.graphics.Matrix
import android.graphics.SurfaceTexture
import android.graphics.drawable.GradientDrawable
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.Image
import android.media.ImageReader
import android.os.Handler
import android.os.HandlerThread
import android.util.Size
import android.view.Surface
import android.view.TextureView
import android.widget.FrameLayout
import android.widget.LinearLayout
import com.google.zxing.BinaryBitmap
import com.google.zxing.LuminanceSource
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import kotlin.math.max
import us.hauken.bound.engine.Act

/**
 * Looks for a code, and tells the engine about each one.
 *
 * @param place where the code is, for TalkBack.
 */
class Finder(private val window: Window, place: String) : FrameLayout(window) {
    /** Android asked, and the owner said no. */
    val settings = window.button("Settings", Kind.MAIN) { window.openSettings() }

    init {
        background = GradientDrawable().apply {
            cornerRadius = window.dp(Space.CORNER.toFloat())
            setColor(Color.rgb(0x2A, 0x2F, 0x3D))
        }
        clipToOutline = true
        contentDescription = "Camera. Point it at the code $place."
        isScreenReaderFocusable = true
        layoutParams = LinearLayout.LayoutParams(FILL, window.dp(HEIGHT))
    }

    /** Returns whether the camera is on, or will be once the owner has answered. */
    fun look(): Boolean {
        if (window.hasCamera && childCount == 0) addView(Camera(window) { window.act(Act.TakeScanned(it)) }, LayoutParams(FILL, FILL))
        val isOn = window.hasCamera || window.isAskingForCamera
        isThere = isOn
        settings.isThere = !isOn
        return isOn
    }

    /** All of it can be seen at once, together with the title. */
    fun arrange(height: Int) {
        val wanted = (height - context.dp(TITLE)).coerceIn(context.dp(160), context.dp(HEIGHT))
        if (wanted != layoutParams.height) layoutParams = layoutParams.apply { this.height = wanted }
    }

    private companion object {
        const val HEIGHT = 440
        const val TITLE = 96
    }
}

/**
 * What the camera sees, and every QR code in it. It's on while it can be seen.
 *
 * @param found hears each code on the main thread, also the same one several times.
 */
private class Camera(context: Context, private val found: (String) -> Unit) : TextureView(context), TextureView.SurfaceTextureListener {
    private val manager = context.getSystemService(CameraManager::class.java)
    private var open: Open? = null
    private var turned = -1
    private val starting = Runnable(::start)

    init { surfaceTextureListener = this }

    override fun onSurfaceTextureAvailable(surface: SurfaceTexture, width: Int, height: Int) = start()

    override fun onSurfaceTextureSizeChanged(surface: SurfaceTexture, width: Int, height: Int) = turn()

    override fun onSurfaceTextureDestroyed(surface: SurfaceTexture): Boolean {
        stop()
        return true
    }

    /** Android says nothing when a phone is turned from one side to the other. */
    override fun onSurfaceTextureUpdated(surface: SurfaceTexture) { if (display?.rotation != turned) turn() }

    /** Also when the owner goes to another app and comes back. */
    override fun onWindowVisibilityChanged(visibility: Int) {
        super.onWindowVisibilityChanged(visibility)
        if (visibility == VISIBLE) start() else stop()
    }

    private fun start() {
        val surface = surfaceTexture ?: return
        if (open != null || windowVisibility != VISIBLE) return
        try {
            lateinit var now: Open
            now = Open(manager, surface, { text -> post { if (open === now) found(text) } }) { post { if (open === now) again() } }
            open = now
            turn()
        } catch (error: Exception) {
            // Another app may have it, or whoever manages the phone doesn't allow it.
            Bound.note("No camera", error)
            again()
        }
    }

    /** It can fail once and then work, or be free again after another app had it. */
    private fun again() {
        stop()
        removeCallbacks(starting)
        postDelayed(starting, 1000)
    }

    private fun stop() {
        open?.close()
        open = null
    }

    /**
     * Fills the view with the middle of the picture, upright. Android stretches it over the view, and has it upright only
     * while the phone is.
     */
    private fun turn() {
        val open = open ?: return
        turned = display?.rotation ?: return
        val (wide, high) = if (open.isSideways) open.size.height to open.size.width else open.size.width to open.size.height
        val isOnSide = turned == Surface.ROTATION_90 || turned == Surface.ROTATION_270
        val fills = if (isOnSide) max(width / high.toFloat(), height / wide.toFloat()) else max(width / wide.toFloat(), height / high.toFloat())
        val (x, y) = width / 2f to height / 2f
        setTransform(Matrix().apply {
            setScale(fills * wide / width, fills * high / height, x, y)
            postRotate(-90f * turned, x, y)
        })
    }
}

/** The camera while it's on. */
private class Open(manager: CameraManager, texture: SurfaceTexture, private val found: (String) -> Unit, private val failed: () -> Unit) {
    private val thread = HandlerThread("camera").apply { start() }
    private val handler = Handler(thread.looper)
    private val reader = QRCodeReader()
    private val images: ImageReader
    private val surface = Surface(texture)
    private var device: CameraDevice? = null
    private var luma = ByteArray(0)
    private var isInverted = false
    @Volatile private var isClosed = false
    val size: Size
    /** Whether its pictures are on their side when the phone is upright. */
    val isSideways: Boolean

    init {
        try {
            val id = manager.cameraIdList.run { firstOrNull { manager.facing(it) == CameraCharacteristics.LENS_FACING_BACK } ?: first() }
            val about = manager.getCameraCharacteristics(id)
            isSideways = about[CameraCharacteristics.SENSOR_ORIENTATION]!! % 180 != 0
            // Enough for a code, and not too much to look at many times a second.
            size = about[CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP]!!.getOutputSizes(ImageFormat.YUV_420_888)
                .run { filter { it.width * it.height <= 1280 * 960 }.maxByOrNull { it.width * it.height } ?: first() }
            val focuses = about[CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES]!!.contains(CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
            images = ImageReader.newInstance(size.width, size.height, ImageFormat.YUV_420_888, 2)
            images.setOnImageAvailableListener({ it.acquireLatestImage()?.use(::look) }, handler)
            texture.setDefaultBufferSize(size.width, size.height)
            open(manager, id, focuses)
        } catch (error: Exception) {
            surface.release()
            thread.quitSafely()
            throw error
        }
    }

    private fun CameraManager.facing(id: String) = getCameraCharacteristics(id)[CameraCharacteristics.LENS_FACING]

    // The screen asks for the permission first, and what Android throws without it is caught.
    @SuppressLint("MissingPermission")
    private fun open(manager: CameraManager, id: String, focuses: Boolean) = manager.openCamera(id, object : CameraDevice.StateCallback() {
        override fun onOpened(camera: CameraDevice) {
            device = camera
            if (isClosed) return camera.close()
            try {
                watch(camera, focuses)
            } catch (error: Exception) {
                fail(error)
            }
        }
        /** The last that's heard of it, also after a failure. */
        override fun onClosed(camera: CameraDevice) {
            images.close()
            surface.release()
            thread.quitSafely()
        }
        override fun onDisconnected(camera: CameraDevice) = end(camera)
        override fun onError(camera: CameraDevice, error: Int) {
            Bound.note("The camera stopped", Exception("$error"))
            end(camera)
        }
    }, handler)

    private fun end(camera: CameraDevice) {
        camera.close()
        failed()
    }

    private fun fail(error: Exception) {
        // It's as it should be if nobody looks anymore.
        if (isClosed) return
        Bound.note("The camera doesn't start", error)
        failed()
    }

    private fun watch(camera: CameraDevice, focuses: Boolean) {
        val outputs = listOf(surface, images.surface)
        val request = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
            outputs.forEach(::addTarget)
            if (focuses) set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
        }.build()
        val state = object : CameraCaptureSession.StateCallback() {
            override fun onConfigured(session: CameraCaptureSession) {
                try {
                    if (!isClosed) session.setRepeatingRequest(request, null, handler)
                } catch (error: Exception) {
                    fail(error)
                }
            }
            override fun onConfigureFailed(session: CameraCaptureSession) = fail(Exception("$size"))
        }
        camera.createCaptureSession(SessionConfiguration(SessionConfiguration.SESSION_REGULAR, outputs.map(::OutputConfiguration), { handler.post(it) }, state))
    }

    /** Only brightness counts for a code. */
    private fun look(image: Image) {
        val plane = image.planes[0]
        val stride = plane.rowStride
        if (luma.size < stride * image.height) luma = ByteArray(stride * image.height)
        plane.buffer.run { get(luma, 0, remaining()) }
        val seen: LuminanceSource = PlanarYUVLuminanceSource(luma, stride, image.height, 0, 0, image.width, image.height, false)
        // A relay's code can be light on dark, as it's in a terminal.
        isInverted = !isInverted
        try {
            found(reader.decode(BinaryBitmap(HybridBinarizer(if (isInverted) seen.invert() else seen))).text)
        } catch (_: ReaderException) {
            // There's none.
        }
    }

    fun close() {
        isClosed = true
        handler.post { device?.close() }
    }
}
