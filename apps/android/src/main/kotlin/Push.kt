package us.hauken.bound

/** The place for push: a relay wakes Bound through Google's push service once there's a file. There's none yet. */
object Push {
    /** Whether this phone and the owner's relay can do that. If not, files wait until Bound is open, and the settings say so. */
    val works get() = false
}
