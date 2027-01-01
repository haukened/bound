package us.hauken.bound

import android.app.assist.AssistStructure.ViewNode
import android.os.CancellationSignal
import android.service.autofill.AutofillService
import android.service.autofill.FillCallback
import android.service.autofill.FillRequest
import android.service.autofill.SaveCallback
import android.service.autofill.SaveRequest
import android.util.Log

/** Fills in nothing, and only writes to Android's log what it's told, so that try.py knows what such services get. */
class Filler : AutofillService() {
    override fun onFillRequest(request: FillRequest, stop: CancellationSignal, answer: FillCallback) {
        val window = request.fillContexts.last().structure
        fun tell(node: ViewNode) {
            Log.i("Filler", "${window.activityComponent.packageName}: ${node.idEntry} ${node.text} ${node.hint}")
            for (place in 0 until node.childCount) tell(node.getChildAt(place))
        }
        for (place in 0 until window.windowNodeCount) tell(window.getWindowNodeAt(place).rootViewNode)
        answer.onSuccess(null)
    }

    override fun onSaveRequest(request: SaveRequest, answer: SaveCallback) = answer.onSuccess()
}
