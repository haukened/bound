package us.hauken.bound

import android.app.KeyguardManager
import android.hardware.biometrics.BiometricManager.Authenticators
import android.hardware.biometrics.BiometricPrompt
import android.os.CancellationSignal
import us.hauken.bound.engine.AsksOwner
import us.hauken.bound.engine.Presence

/** Has Android ask for the owner's fingerprint, PIN or pattern, which also opens their key if that's needed. */
object Owner {
    private var lock: OwnersLock? = null

    /** Making and opening keys can take seconds, so that isn't done on the main thread. Nor does [answer] come there. */
    fun confirm(window: Window, asks: AsksOwner, answer: (Presence) -> Unit) = Bound.aside {
        // The last one may have sealed nothing.
        lock?.end()
        lock = null
        if (!asks.opensKey) {
            if (!Bound.app.getSystemService(KeyguardManager::class.java).isDeviceSecure) return@aside answer(Presence.NO_PIN)
            return@aside ask(window, asks.what, null) { answer(if (it) Presence.CONFIRMED else Presence.REFUSED) }
        }
        fun fail() {
            answer(Presence.REFUSED)
            Bound.onScreen { if (!window.isDestroyed) window.ask("Not confirmed", "Try again.", null) {} }
        }
        when (val ready = OwnersLock.prepare(Bound.app, Bound.safe.ownersFile())) {
            is Ready.Ask -> {
                lock = ready.lock
                ask(window, asks.what, BiometricPrompt.CryptoObject(ready.lock.cipher)) { isThere ->
                    when {
                        !isThere -> {
                            ready.lock.end()
                            answer(Presence.REFUSED)
                        }
                        Bound.safe.confirmed(asks.number, ready.lock) -> answer(Presence.CONFIRMED)
                        else -> fail()
                    }
                }
            }
            Ready.NoScreenLock -> answer(Presence.NO_PIN)
            // The engine finds out why, and says so.
            Ready.Lost -> answer(Presence.REFUSED)
            Ready.TryAgain -> fail()
        }
    }

    private fun ask(window: Window, what: String, opens: BiometricPrompt.CryptoObject?, then: (Boolean) -> Unit) = Bound.onScreen {
        fun tell(isThere: Boolean) = Bound.aside { then(isThere) }
        if (window.isDestroyed) return@onScreen tell(false)
        val prompt = BiometricPrompt.Builder(window).setTitle("Confirm to $what").setAllowedAuthenticators(Authenticators.BIOMETRIC_STRONG or Authenticators.DEVICE_CREDENTIAL).build()
        val answers = object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) = tell(true)
            override fun onAuthenticationError(code: Int, text: CharSequence) = tell(false)
        }
        if (opens == null) prompt.authenticate(CancellationSignal(), window.mainExecutor, answers) else prompt.authenticate(opens, CancellationSignal(), window.mainExecutor, answers)
    }
}
