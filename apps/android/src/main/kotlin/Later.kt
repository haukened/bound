package us.hauken.bound

import android.content.pm.PackageManager
import us.hauken.bound.engine.Act
import us.hauken.bound.engine.Adding
import us.hauken.bound.engine.AddingStep
import us.hauken.bound.engine.Entry

// LATER: everything in this file stands in for what the engine doesn't have yet. It goes once the engine has it, and the
// screens that use it then look at `Shown` and send an `Act` instead.

object Later {
    /** LATER: `AddingStep::Scanning`. The camera comes first when adding, until the owner chooses something else. */
    private var scans = false

    fun isScanning(adding: Adding) = scans && (adding.step == AddingStep.Preparing || adding.step is AddingStep.Code)

    /** LATER: `Entry::Scan`. */
    fun scan() {
        scans = true
        Bound.changed()
    }

    fun hear(act: Act) {
        when (act) {
            is Act.Join, Act.AddDevice, Act.AddPerson -> {
                scans = Bound.app.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)
                if (!scans) Bound.act(Act.ChooseEntry(Entry.TYPE))
            }
            is Act.ChooseEntry -> scans = false
            else -> {}
        }
    }

    /** LATER: `Act::TakeScanned`. */
    fun takeScanned(text: String) = android.util.Log.i("Bound", "Scanned ${text.length} letters").let {}
}
