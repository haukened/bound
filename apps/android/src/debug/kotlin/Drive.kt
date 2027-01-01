package us.hauken.bound

import android.accessibilityservice.AccessibilityServiceInfo
import android.app.Activity
import android.app.Instrumentation
import android.app.UiAutomation
import android.graphics.Rect
import android.net.LocalServerSocket
import android.os.Bundle
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityNodeInfo.AccessibilityAction
import android.view.accessibility.AccessibilityWindowInfo
import java.io.IOException
import org.json.JSONArray
import org.json.JSONObject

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
            "fill" -> done(at?.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, Bundle().apply {
                putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, asked.getString("text"))
            }))
            "pretend" -> done(Pretend.start(asked.getString("text")))
            else -> done(false)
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
                put("says", (node.contentDescription ?: node.text ?: "").toString())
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
        automation.clearCache()
        // Without Android's own bars and the keyboard.
        for (window in automation.windows) {
            if (window.type == AccessibilityWindowInfo.TYPE_APPLICATION || window.isFocused && window.type != AccessibilityWindowInfo.TYPE_INPUT_METHOD) window.root?.let { look(it, -1) }
        }
        last = found
        return all
    }
}
