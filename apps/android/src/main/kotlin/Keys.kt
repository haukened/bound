package us.hauken.bound

import android.app.KeyguardManager
import android.content.Context
import android.security.keystore.KeyGenParameterSpec.Builder
import android.security.keystore.KeyInfo
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties.*
import android.security.keystore.StrongBoxUnavailableException
import android.util.Log
import com.sun.jna.Pointer
import java.math.BigInteger
import java.security.AlgorithmParameters
import java.security.Key
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.PrivateKey
import java.security.PublicKey
import java.security.SecureRandom
import java.security.UnrecoverableKeyException
import java.security.interfaces.ECPublicKey
import java.security.spec.ECFieldFp
import java.security.spec.ECGenParameterSpec
import java.security.spec.ECParameterSpec
import java.security.spec.ECPoint
import java.security.spec.ECPublicKeySpec
import javax.crypto.Cipher
import javax.crypto.KeyAgreement
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.SecretKeyFactory
import javax.crypto.spec.GCMParameterSpec
import us.hauken.bound.android.Agreed
import us.hauken.bound.android.KeyPlace
import us.hauken.bound.android.Keystore
import us.hauken.bound.android.Made
import us.hauken.bound.android.OwnersFile
import us.hauken.bound.android.OwnersKey
import us.hauken.bound.android.OwnersLockState

private const val ANDROID = "AndroidKeyStore"
private const val AES = "AES/GCM/NoPadding"
private const val NONCE = 12

private val store get() = KeyStore.getInstance(ANDROID).apply { load(null) }

/**
 * In the security chip if there is one, or else wherever Android has room for it. Some phones say they have a chip and then
 * fail in many ways, or make a key that doesn't work. So [make] also tries the key.
 */
private fun <T> strongest(alias: String, make: (Boolean) -> T): T {
    for (strong in listOf(true, false)) try { return make(strong) } catch (error: Exception) {
        attempt("delete a key that doesn't work") { store.deleteEntry(alias) }
        if (!strong) throw error
        if (error !is StrongBoxUnavailableException) Log.w("Bound", "The security chip failed: ${error.javaClass.simpleName}")
    }
    error("There's no third place")
}

private fun place(key: Key): KeyPlace {
    val about = if (key is SecretKey) SecretKeyFactory.getInstance(key.algorithm, ANDROID).getKeySpec(key, KeyInfo::class.java) as KeyInfo
        else KeyFactory.getInstance(key.algorithm, ANDROID).getKeySpec(key, KeyInfo::class.java)
    return when (about.securityLevel) {
        SECURITY_LEVEL_STRONGBOX -> KeyPlace.STRONG_BOX
        SECURITY_LEVEL_TRUSTED_ENVIRONMENT, SECURITY_LEVEL_UNKNOWN_SECURE -> KeyPlace.TRUSTED_ENVIRONMENT
        else -> KeyPlace.SOFTWARE
    }
}

private fun makeAes(alias: String, strong: Boolean, more: Builder.() -> Unit = {}): SecretKey =
    KeyGenerator.getInstance(KEY_ALGORITHM_AES, ANDROID).run {
        init(Builder(alias, PURPOSE_ENCRYPT or PURPOSE_DECRYPT).setKeySize(256).setBlockModes(BLOCK_MODE_GCM)
            .setEncryptionPaddings(ENCRYPTION_PADDING_NONE).setIsStrongBoxBacked(strong).apply(more).build())
        generateKey()
    }

/** One that works without the owner. */
private fun makeAes(alias: String) = strongest(alias) { strong ->
    makeAes(alias, strong).also { key ->
        val sample = ByteArray(16) { it.toByte() }
        val seal = Cipher.getInstance(AES).apply { init(Cipher.ENCRYPT_MODE, key) }
        val sealed = seal.doFinal(sample)
        val open = Cipher.getInstance(AES).apply { init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, seal.iv)) }
        check(open.doFinal(sealed).contentEquals(sample))
    }
}

private fun makePair(alias: String) = strongest(alias) { strong ->
    KeyPairGenerator.getInstance(KEY_ALGORITHM_EC, ANDROID).run {
        initialize(Builder(alias, PURPOSE_AGREE_KEY).setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1")).setIsStrongBoxBacked(strong).build())
        generateKeyPair()
    }.also { pair ->
        // Both sides have to get the same secret.
        val other = KeyPairGenerator.getInstance("EC").apply { initialize(ECGenParameterSpec("secp256r1")) }.generateKeyPair()
        val here = KeyAgreement.getInstance("ECDH", ANDROID).apply { init(pair.private); doPhase(other.public, true) }.generateSecret()
        val there = KeyAgreement.getInstance("ECDH").apply { init(other.private); doPhase(read(pair.public.point()), true) }.generateSecret()
        check(here.size == 32 && here.contentEquals(there))
    }
}

private val curve = AlgorithmParameters.getInstance("EC").apply { init(ECGenParameterSpec("secp256r1")) }.getParameterSpec(ECParameterSpec::class.java)

private fun BigInteger.bytes() = toByteArray().let { if (it.size > 32) it.copyOfRange(it.size - 32, it.size) else ByteArray(32 - it.size) + it }

private fun PublicKey.point() = (this as ECPublicKey).w.let { byteArrayOf(4) + it.affineX.bytes() + it.affineY.bytes() }

/** Returns nothing if it isn't on the curve. */
private fun read(point: ByteArray): ECPublicKey? {
    if (point.size != 65 || point[0] != 4.toByte()) return null
    val (x, y) = BigInteger(1, point.copyOfRange(1, 33)) to BigInteger(1, point.copyOfRange(33, 65))
    val p = (curve.curve.field as ECFieldFp).p
    val isOnCurve = x < p && y < p && (y * y - (x * x * x + curve.curve.a * x + curve.curve.b)).mod(p).signum() == 0
    return if (isOnCurve) KeyFactory.getInstance("EC").generatePublic(ECPublicKeySpec(ECPoint(x, y), curve)) as ECPublicKey else null
}

/** Uses bytes, and then wipes them. Android may have copies that nobody can reach. */
private inline fun <T> ByteArray.once(use: (ByteArray) -> T): T = try { use(this) } finally { fill(0) }

private fun Cipher.seal(purpose: String, secret: ULong, length: Int): ByteArray {
    updateAAD(purpose.toByteArray())
    return iv.also { check(it.size == NONCE) } + Pointer(secret.toLong()).getByteArray(0, length).once { doFinal(it) }
}

private fun Cipher.open(purpose: String, sealed: ByteArray, from: Int, secret: ULong, longest: Int = Int.MAX_VALUE) {
    updateAAD(purpose.toByteArray())
    doFinal(sealed, from, sealed.size - from).once {
        check(it.size <= longest)
        Pointer(secret.toLong()).write(0, it, 0, it.size)
    }
}

/** Names no key and no file, as it's in the log. */
private fun <T> attempt(what: String, act: () -> T): T? =
    try { act() } catch (error: Exception) { Log.w("Bound", "Keystore can't $what: ${error.javaClass.simpleName}"); null }

/** The keys that work without the owner, also while the phone is locked. */
class AndroidKeystore(private val context: Context) : Keystore {
    override fun make(name: String): Made? {
        val made = attempt("make keys") {
            val pair = makePair("$name agree")
            Made(pair.public.point(), maxOf(place(pair.private), place(makeAes("$name seal"))))
        }
        if (made == null) delete(name)
        return made
    }

    override fun delete(name: String) = attempt("delete keys") {
        for (alias in listOf("$name agree", "$name seal")) if (store.containsAlias(alias)) store.deleteEntry(alias)
    } != null

    override fun agree(name: String, point: ByteArray, secret: ULong): Agreed {
        val other = read(point) ?: return Agreed.NOT_A_POINT
        return attempt("agree") {
            KeyAgreement.getInstance("ECDH", ANDROID).run {
                init(store.getKey("$name agree", null) as PrivateKey)
                doPhase(other, true)
                generateSecret().once { check(it.size == 32); Pointer(secret.toLong()).write(0, it, 0, 32) }
            }
            Agreed.DONE
        } ?: Agreed.REFUSED
    }

    override fun seal(name: String, purpose: String, secret: ULong, length: UInt) = attempt("seal") {
        val key = store.getKey("$name seal", null) as SecretKey? ?: makeAes("$name seal")
        Cipher.getInstance(AES).run { init(Cipher.ENCRYPT_MODE, key); seal(purpose, secret, length.toInt()) }
    }

    override fun open(name: String, purpose: String, sealed: ByteArray, secret: ULong) = attempt("open") {
        Cipher.getInstance(AES).run {
            init(Cipher.DECRYPT_MODE, store.getKey("$name seal", null), GCMParameterSpec(128, sealed, 0, NONCE))
            open(purpose, sealed, NONCE, secret)
        }
    } != null

    override fun keepOwners(sealed: List<ByteArray>) = attempt("delete unused keys") {
        val kept = sealed.mapNotNull { OwnersLock.alias(it) } + listOfNotNull(OwnersLock.waiting)
        for (alias in store.aliases().toList()) if (alias.startsWith(OwnersLock.PREFIX) && alias !in kept) store.deleteEntry(alias)
    } != null

    override fun owners(sealed: ByteArray?) = OwnersLock.state(context, sealed)
}

/**
 * The AES key for the owner's key. Give [cipher] to the prompt for their fingerprint or PIN. Once they've confirmed, this
 * works a single time. What it seals begins with the name of the AES key.
 */
class OwnersLock private constructor(val cipher: Cipher, private val alias: String, private val isNew: Boolean) : OwnersKey {
    private var isUsed = false

    override fun seal(purpose: String, secret: ULong, length: UInt) = attempt("seal the owner's key") {
        check(isNew)
        val sealed = cipher.seal(purpose, secret, length.toInt())
        isUsed = true
        byteArrayOf(alias.length.toByte()) + alias.toByteArray() + sealed
    }

    override fun open(purpose: String, sealed: ByteArray, secret: ULong) = attempt("open the owner's key") {
        check(!isNew && alias(sealed) == alias)
        cipher.open(purpose, sealed, 1 + alias.length + NONCE, secret, 32)
    } != null

    /** Call it once what they confirmed is over, or they said no. An AES key that sealed nothing goes again. */
    fun end() {
        if (isNew && !isUsed) attempt("delete an unused key") { store.deleteEntry(alias) }
        if (waiting == alias) waiting = null
    }

    companion object {
        const val PREFIX = "owner "

        /** One that the owner is being asked to unlock. No file names it yet. */
        @Volatile var waiting: String? = null
            private set

        /** Returns nothing if the file is damaged. */
        fun alias(sealed: ByteArray): String? {
            val length = sealed.firstOrNull()?.toInt() ?: return null
            return if (length > 0 && sealed.size > 1 + length + NONCE) String(sealed, 1, length).takeIf { it.startsWith(PREFIX) } else null
        }

        /** One that Android refused for good when it was to be opened. Looking it up doesn't always say so. */
        @Volatile private var refused: String? = null

        /** Never asks the owner, and starts nothing that the hardware would have to remember. */
        fun state(context: Context, sealed: ByteArray?): OwnersLockState {
            if (sealed != null) {
                val alias = alias(sealed) ?: return OwnersLockState.NAMELESS
                val isThere = attempt("look up the owner's key") { alias != refused && find(alias) != null } ?: return OwnersLockState.UNKNOWN
                if (!isThere) return OwnersLockState.DELETED
            }
            return if (hasScreenLock(context)) OwnersLockState.THERE else OwnersLockState.NO_SCREEN_LOCK
        }

        private fun hasScreenLock(context: Context) = context.getSystemService(KeyguardManager::class.java).isDeviceSecure

        /** Returns nothing if it's gone for good. */
        private fun find(alias: String): Key? = try { store.getKey(alias, null) } catch (_: KeyPermanentlyInvalidatedException) { null } catch (error: UnrecoverableKeyException) {
            // Android's getKey turns the exception above into this one, without a cause. Any other failure has one.
            if (error.cause == null) null else throw error
        }

        /** What to do about a change that the owner has to confirm now. */
        fun prepare(context: Context, file: OwnersFile): Ready {
            val ready = attempt("prepare the owner's key") {
                when (file) {
                    is OwnersFile.Sealed -> open(file.sealed)
                    OwnersFile.Lost -> Ready.Lost
                    OwnersFile.Unreadable -> Ready.TryAgain
                    OwnersFile.New -> null
                }
            } ?: if (file == OwnersFile.New) null else Ready.TryAgain
            // Removing the screen lock is what loses the key, and a new lock doesn't bring it back. So that comes first.
            if (ready == Ready.Lost) return ready
            if (!hasScreenLock(context)) return Ready.NoScreenLock
            return ready ?: attempt("make the owner's key") { Ready.Ask(new()) } ?: Ready.TryAgain
        }

        private fun new(): OwnersLock {
            val alias = "$PREFIX${BigInteger(64, SecureRandom()).toString(16)}"
            waiting = alias
            // Only the owner can try it.
            val cipher = strongest(alias) { strong ->
                val key = makeAes(alias, strong) {
                    setUserAuthenticationRequired(true)
                    // Zero seconds: each use needs the owner again.
                    setUserAuthenticationParameters(0, AUTH_BIOMETRIC_STRONG or AUTH_DEVICE_CREDENTIAL)
                }
                Cipher.getInstance(AES).apply { init(Cipher.ENCRYPT_MODE, key) }
            }
            return OwnersLock(cipher, alias, true)
        }

        private fun open(sealed: ByteArray): Ready {
            val alias = alias(sealed) ?: return Ready.Lost
            val key = find(alias) ?: return Ready.Lost
            return try {
                val cipher = Cipher.getInstance(AES).apply { init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, sealed, 1 + alias.length, NONCE)) }
                Ready.Ask(OwnersLock(cipher, alias, false))
            } catch (_: KeyPermanentlyInvalidatedException) {
                refused = alias
                Ready.Lost
            }
        }
    }
}

/** Whether the owner can confirm a change now. */
sealed interface Ready {
    /** Ask for their fingerprint or PIN, with this. */
    class Ask(val lock: OwnersLock) : Ready

    /** The key is gone for good. The engine finds out why, and tells the owner what to do. Everything else still works. */
    data object Lost : Ready

    /** There's no screen lock, so there's nothing to ask for. */
    data object NoScreenLock : Ready

    /** Something failed that may work the next time. */
    data object TryAgain : Ready
}
