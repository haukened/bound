package us.hauken.bound

import android.accessibilityservice.AccessibilityServiceInfo
import android.app.Activity
import android.app.Instrumentation
import android.app.UiAutomation
import android.content.ContentValues
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.Shader
import android.net.LocalServerSocket
import android.os.Build
import android.os.Bundle
import android.os.Parcel
import android.provider.MediaStore
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityNodeInfo.AccessibilityAction
import android.view.accessibility.AccessibilityWindowInfo
import java.io.IOException
import org.json.JSONArray
import org.json.JSONObject
import us.hauken.bound.engine.Notice
import us.hauken.bound.engine.NoticeKind

/**
 * Lets try.py use Bound the way TalkBack does. It sends a line of JSON for each request: {"do": "see"} answers with
 * everything on the screen, and {"do": "click", "at": 3} acts on the third thing of the last answer.
 */
class Drive : Instrumentation() {
    private var last = listOf<AccessibilityNodeInfo>()
    private lateinit var automation: UiAutomation

    override fun onCreate(arguments: Bundle?) = start()

    override fun callActivityOnResume(activity: Activity) {
        super.callActivityOnResume(activity)
        (activity as? Window)?.let { Pretend.window = it }
    }

    override fun onStart() {
        automation = uiAutomation
        automation.serviceInfo = automation.serviceInfo.apply { 
            // Only what TalkBack gets.
            flags = flags or AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS and AccessibilityServiceInfo.FLAG_INCLUDE_NOT_IMPORTANT_VIEWS.inv()
        }
        val server = LocalServerSocket("bound-try")
        while (true) server.accept().use { socket ->
            val out = socket.outputStream.writer()
            try {
                for (line in socket.inputStream.bufferedReader().lineSequence()) {
                    out.write(answer(JSONObject(line)).toString() + "\n")
                    out.flush()
                }
            } catch (_: IOException) {}
        }
    }

    private fun answer(asked: JSONObject): JSONObject {
        val at = last.getOrNull(asked.optInt("at", -1))
        return when (asked.getString("do")) {
            "see" -> JSONObject().put("all", see())
            "click" -> done(at?.performAction(AccessibilityNodeInfo.ACTION_CLICK))
            "scroll" -> done(at?.performAction(AccessibilityAction.ACTION_SCROLL_FORWARD.id))
            "up" -> done(at?.performAction(AccessibilityAction.ACTION_SCROLL_BACKWARD.id))
            "fill" -> done(at?.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, Bundle().apply {
                putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, asked.getString("text"))
            }))
            "photo" -> done(makePhoto(asked.getString("text"), asked.optString("folder", "Pictures"), asked.optString("color")))
            "saves" -> JSONObject().put("text", saves())
            "secret" -> JSONObject().put("done", true).also { Bound.isSecret = asked.getString("text") == "on" }
            // As the engine would, about the file that Pretend shows.
            "notice" -> JSONObject().put("done", true).also { Bound.tell(Notice(ByteArray(16) { 1 }, false, NoticeKind.ASKS, "From My Mac", "Notes.txt, 6 bytes", true, "")) }
            "pretend" -> done(Pretend.start(asked.getString("text")))
            else -> done(false)
        }
    }

    /** Puts a picture in the photo library. */
    private fun makePhoto(name: String, folder: String, color: String): Boolean {
        val picture = Bitmap.createBitmap(1200, 900, Bitmap.Config.ARGB_8888)
        val sky = LinearGradient(0f, 0f, 1200f, 900f, 0xff1b3cdc.toInt(), 0xffffb45e.toInt(), Shader.TileMode.CLAMP)
        if (color == "") Canvas(picture).drawPaint(Paint().apply { shader = sky }) else picture.eraseColor(Color.parseColor(color))
        val all = targetContext.contentResolver
        val place = all.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, name)
            put(MediaStore.MediaColumns.RELATIVE_PATH, folder)
            put(MediaStore.MediaColumns.MIME_TYPE, "image/jpeg")
        }) ?: return false
        return all.openOutputStream(place)!!.use { picture.compress(Bitmap.CompressFormat.JPEG, 90, it) }
    }

    /** Everything that Android would keep to make the window again, as text. Names and typed text show up in it as they are. */
    private fun saves(): String {
        val kept = Bundle()
        runOnMainSync { Pretend.window?.let { callActivityOnSaveInstanceState(it, kept) } }
        val parcel = Parcel.obtain()
        try {
            parcel.writeBundle(kept)
            return String(parcel.marshall(), Charsets.ISO_8859_1).filter { it in ' '..'~' }
        } finally {
            parcel.recycle()
        }
    }

    private fun done(isDone: Boolean?) = JSONObject().put("done", isDone == true)

    private fun see(): JSONArray {
        val found = mutableListOf<AccessibilityNodeInfo>()
        val all = JSONArray()
        fun look(node: AccessibilityNodeInfo, parent: Int) {
            if (!node.isVisibleToUser) return
            val own = found.size
            found += node
            val place = Rect().also(node::getBoundsInScreen)
            all.put(JSONObject().apply {
                put("parent", parent)
                put("says", (node.contentDescription ?: node.text ?: "").toString().replace("\u200b", ""))
                put("hint", (node.hintText ?: "").toString())
                put("state", (node.stateDescription ?: "").toString())
                put("error", (node.error ?: "").toString())
                put("kind", (node.className ?: "").toString().substringAfterLast('.'))
                put("app", node.packageName)
                put("box", JSONArray(listOf(place.left, place.top, place.right, place.bottom)))
                for ((name, isSo) in listOf(
                    "click" to node.isClickable, "on" to node.isEnabled, "checked" to node.isChecked, "checkable" to node.isCheckable,
                    "heading" to node.isHeading, "focused" to node.isFocused, "chosen" to node.isSelected, "scrolls" to node.isScrollable,
                )) if (isSo) put(name, true)
            })
            for (child in 0 until node.childCount) node.getChild(child)?.let { look(it, own) }
        }
        // Before Android 14, setting this again does the same.
        if (Build.VERSION.SDK_INT >= 34) automation.clearCache() else automation.serviceInfo = automation.serviceInfo
        // Without Android's own bars and the keyboard.
        for (window in automation.windows) {
            if (window.type == AccessibilityWindowInfo.TYPE_APPLICATION || window.isFocused && window.type != AccessibilityWindowInfo.TYPE_INPUT_METHOD) window.root?.let { look(it, -1) }
        }
        last = found
        return all
    }
}
