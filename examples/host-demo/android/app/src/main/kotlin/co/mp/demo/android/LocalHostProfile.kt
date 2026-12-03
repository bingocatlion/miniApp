package co.mp.demo.android

import android.content.Context
import co.mp.sdk.AndroidSecureCredentialStore
import co.mp.sdk.MpConfig
import co.mp.sdk.MpSdk
import co.mp.sdk.MpSdkBuilder
import co.mp.sdk.MpWire2Config
import co.mp.sdk.PlatformConsentUi
import co.mp.sdk.PlatformDeviceSigner
import org.bouncycastle.crypto.params.Ed25519PrivateKeyParameters
import org.bouncycastle.crypto.signers.Ed25519Signer
import org.json.JSONObject
import java.io.File

/** Loads one app-private profile for either typed native demo. */
internal suspend fun buildLocalHostSdk(
    context: Context,
    profile: JSONObject,
    storage: File,
    nativeAccount: Boolean = false,
    consent: PlatformConsentUi? = null,
): MpSdk {
    val seed = profile.keyBytes("signer_seed")
    val signer = try {
        Ed25519PrivateKeyParameters(seed, 0)
    } finally {
        seed.fill(0)
    }
    val noise = profile.keyBytes("noise_key")
    return try {
        val config = MpConfig(
            hostKey = profile.getString("host_key"),
            hostSecret = profile.getString("host_secret"),
            baseUrl = profile.optString("base_url").ifBlank { profile.getString("origin") },
            authIssuer = profile.optString("auth_issuer").takeIf { it.isNotBlank() },
            storageRoot = storage.absolutePath,
            deviceId = profile.optString("device_id", "f7-android-demo"),
            platform = "android",
            devicePublicKey = signer.generatePublicKey().encoded,
            virtualFilePrefix = null,
            im = MpWire2Config(profile.getString("wire_app_ref"), noise),
        )
        val deviceSigner = DeviceSigner(signer)
        val builder = if (nativeAccount) MpSdkBuilder.forNativeAccount(config, deviceSigner)
        else MpSdkBuilder(config, deviceSigner)
        builder.use {
            consent?.let(it::setConsentUi)
            it.setSecureCredentialStore(AndroidSecureCredentialStore(context))
            it.build()
        }
    } finally {
        noise.fill(0)
    }
}

/** Signs the enrolled device's challenge on the SDK runtime. */
private class DeviceSigner(private val key: Ed25519PrivateKeyParameters) : PlatformDeviceSigner {
    override fun signDevice(input: ByteArray): ByteArray = Ed25519Signer().run {
        init(true, key)
        update(input, 0, input.size)
        generateSignature()
    }
}

/** Reads a fixed-width SDK key without truncating a malformed profile. */
private fun JSONObject.keyBytes(field: String): ByteArray {
    val values = getJSONArray(field)
    require(values.length() == 32)
    return ByteArray(32) { index -> values.getInt(index).also { require(it in 0..255) }.toByte() }
}
