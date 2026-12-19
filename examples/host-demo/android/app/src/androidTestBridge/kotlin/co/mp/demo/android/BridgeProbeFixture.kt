package co.mp.demo.android

import android.content.Context
import android.os.Looper
import co.mp.sdk.MpConfig
import co.mp.sdk.MpWire2Config
import co.mp.sdk.PlatformConsentUi
import co.mp.sdk.PlatformDeviceSigner
import co.mp.sdk.dimina.MpPlatform
import kotlinx.coroutines.suspendCancellableCoroutine
import org.bouncycastle.crypto.params.Ed25519PrivateKeyParameters
import org.bouncycastle.crypto.signers.Ed25519Signer
import java.io.File
import java.net.URI
import java.security.SecureRandom
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

/** Builds the real native platform and verifies the platform callback runs on Android's main Looper. */
internal suspend fun initProbePlatform(
    context: Context,
    origin: URI,
    storage: File,
    hostKey: String = "hk_${"A".repeat(24)}",
    hostSecret: String = "A".repeat(43),
    im: MpWire2Config? = null,
    consent: PlatformConsentUi? = null,
): MpPlatform = suspendCancellableCoroutine { pending ->
    val key = Ed25519PrivateKeyParameters(SecureRandom())
    val config = MpConfig(
        hostKey = hostKey,
        hostSecret = hostSecret,
        baseUrl = origin.toASCIIString(),
        authIssuer = null,
        storageRoot = storage.absolutePath,
        deviceId = "android-bridge-fixture",
        platform = "android",
        devicePublicKey = key.generatePublicKey().encoded,
        virtualFilePrefix = null,
        im = im,
    )
    val signer = object : PlatformDeviceSigner {
        override fun signDevice(input: ByteArray): ByteArray = Ed25519Signer().run {
            init(true, key)
            update(input, 0, input.size)
            generateSignature()
        }
    }
    MpPlatform.init(context, config, signer, consent) { platform, error ->
        when {
            Looper.myLooper() != Looper.getMainLooper() ->
                pending.resumeWithException(AssertionError("Platform callback missed the main Looper"))
            platform == null -> pending.resumeWithException(AssertionError(error))
            pending.isActive -> pending.resume(platform)
            else -> platform.close()
        }
    }
}
