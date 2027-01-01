package us.hauken.bound

import android.app.Activity
import android.app.assist.AssistStructure
import android.app.assist.AssistStructure.ViewNode
import android.os.Bundle
import android.os.CancellationSignal
import android.service.autofill.AutofillService
import android.service.autofill.FillCallback
import android.service.autofill.FillRequest
import android.service.autofill.FillResponse
import android.service.autofill.SaveCallback
import android.service.autofill.SaveInfo
import android.service.autofill.SaveRequest
import android.util.Log
import android.widget.EditText

/** A field as other apps have them, of which such services hear all. Otherwise hearing nothing would prove nothing. */
class PlainField : Activity() {
    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)
        setContentView(EditText(this).apply { hint = "Plain" })
    }
}

/**
 * Fills in nothing, and only writes to Android's log what it's told, so that try.py knows what such services get. It
 * asks for everything that's typed, which Android offers to save once the fields are gone.
 */
class Filler : AutofillService() {
    private fun tell(what: String, window: AssistStructure): List<ViewNode> {
        val fields = mutableListOf<ViewNode>()
        fun tell(node: ViewNode) {
            val typed = node.autofillValue?.takeIf { it.isText }?.textValue ?: ""
            Log.i("Filler", "$what ${window.activityComponent.packageName}: ${node.className}|${node.text ?: ""}|${node.hint ?: ""}|$typed")
            if (node.className?.endsWith("EditText") == true) fields += node
            for (place in 0 until node.childCount) tell(node.getChildAt(place))
        }
        for (place in 0 until window.windowNodeCount) tell(window.getWindowNodeAt(place).rootViewNode)
        return fields
    }

    override fun onFillRequest(request: FillRequest, stop: CancellationSignal, answer: FillCallback) {
        val fields = tell("fill", request.fillContexts.last().structure).mapNotNull { it.autofillId }.toTypedArray()
        if (fields.isEmpty()) return answer.onSuccess(null)
        val save = SaveInfo.Builder(SaveInfo.SAVE_DATA_TYPE_GENERIC).setOptionalIds(fields).setFlags(SaveInfo.FLAG_SAVE_ON_ALL_VIEWS_INVISIBLE)
        answer.onSuccess(FillResponse.Builder().setSaveInfo(save.build()).build())
    }

    override fun onSaveRequest(request: SaveRequest, answer: SaveCallback) {
        for (context in request.fillContexts) tell("save", context.structure)
        answer.onSuccess()
    }
}
