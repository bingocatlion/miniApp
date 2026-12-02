package co.mp.demo.android

import co.mp.sdk.AppSession
import co.mp.sdk.BindOptions
import co.mp.sdk.EventListener
import co.mp.sdk.ImClient
import co.mp.sdk.ImMessageListener
import co.mp.sdk.MpConfig
import co.mp.sdk.MpSdk
import co.mp.sdk.MpSdkBuilder
import co.mp.sdk.MpWire2Config
import co.mp.sdk.PlatformDeviceSigner
import co.mp.sdk.Subscription
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import org.bouncycastle.crypto.params.Ed25519PrivateKeyParameters
import org.bouncycastle.crypto.signers.Ed25519Signer
import org.json.JSONObject
import java.io.File
import java.util.UUID

/** The authorized launch and its subscriptions share the screen's lifetime. */
internal class BoundHostIm private constructor(
    private val sdk: MpSdk,
    private val app: AppSession,
    private val ticket: String,
    private val messages: Subscription,
    private val readiness: Subscription,
) {
    /** Connects or resumes the exact application session. */
    suspend fun connect(): ImClient = app.im()

    /** Revokes the current host account through the SDK. */
    suspend fun logout() = sdk.onHostLogout()

    /** Stops callbacks before closing the launch and releasing native resources. */
    suspend fun close() = withContext(NonCancellable) {
        sdk.use {
            app.use {
                try {
                    messages.use { it.cancel() }
                } finally {
                    readiness.use { it.cancel() }
                    runCatching { sdk.closeLaunchTicket(ticket, app.appId()) }
                }
            }
            sdk.shutdown()
        }
    }

    companion object {
        /** Binds the approved local fixture profile and subscribes before opening Wire2. */
        suspend fun open(
            profile: JSONObject,
            storage: File,
            messages: ImMessageListener,
            readiness: EventListener,
        ): BoundHostIm {
            val appId = profile.getString("app_id")
            val seed = profile.keyBytes("signer_seed")
            val signer = try {
                Ed25519PrivateKeyParameters(seed, 0)
            } finally {
                seed.fill(0)
            }
            val noise = profile.keyBytes("noise_key")
            val sdk = try {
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
                MpSdkBuilder(config, DeviceSigner(signer)).use { it.build() }
            } finally {
                noise.fill(0)
            }
            try {
                val plan = sdk.prepareLaunch(appId)
                check(plan.allowed)
                val ticket = requireNotNull(plan.ticket)
                sdk.verifyLaunchTicket(ticket, appId)
                val app = sdk.bindApp(appId, BindOptions(ticket, profile.getString("host_user_token")))
                try {
                    val incoming = app.subscribeImMessages(messages)
                    try {
                        val metadata = JSONObject()
                            .put("v", 1).put("appId", appId).put("ticket", ticket).put("rid", newRequestId())
                        sdk.bridgeInvoke("MPUpdate", "MPUpdate.watch", JSONObject().put("__mp", metadata).toString(), appId)
                        val state = sdk.bridgeSubscribe("MPUpdate", ticket, readiness, appId)
                        return BoundHostIm(sdk, app, ticket, incoming, state)
                    } catch (failure: Exception) {
                        incoming.use { it.cancel() }
                        throw failure
                    }
                } catch (failure: Exception) {
                    app.close()
                    throw failure
                }
            } catch (failure: Exception) {
                withContext(NonCancellable) { runCatching { sdk.use { it.shutdown() } } }
                throw failure
            }
        }
    }
}

/** Signs the SDK device proof using the enrolled local fixture's Ed25519 identity. */
private class DeviceSigner(private val key: Ed25519PrivateKeyParameters) : PlatformDeviceSigner {
    override fun signDevice(input: ByteArray): ByteArray = Ed25519Signer().run {
        init(true, key)
        update(input, 0, input.size)
        generateSignature()
    }
}

/** Decodes the SDK fixture's exact 32-byte key without truncating malformed values. */
private fun JSONObject.keyBytes(field: String): ByteArray {
    val values = getJSONArray(field)
    require(values.length() == 32)
    return ByteArray(32) { index -> values.getInt(index).also { require(it in 0..255) }.toByte() }
}

/** Creates the UUIDv7 correlation ID required by the SDK bridge. */
internal fun newRequestId(): String {
    val random = UUID.randomUUID()
    val timeAndVersion = (System.currentTimeMillis() shl 16) or 0x7000L
    return UUID(timeAndVersion or (random.mostSignificantBits and 0x0fffL), random.leastSignificantBits).toString()
}
