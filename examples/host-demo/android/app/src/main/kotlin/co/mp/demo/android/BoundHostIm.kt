package co.mp.demo.android

import co.mp.sdk.AppSession
import co.mp.sdk.BindOptions
import co.mp.sdk.EventListener
import co.mp.sdk.ImClient
import co.mp.sdk.ImMessageListener
import co.mp.sdk.MpSdk
import co.mp.sdk.Subscription
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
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
            val sdk = buildLocalHostSdk(profile, storage)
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

/** Creates the UUIDv7 correlation ID required by the SDK bridge. */
internal fun newRequestId(): String {
    val random = UUID.randomUUID()
    val timeAndVersion = (System.currentTimeMillis() shl 16) or 0x7000L
    return UUID(timeAndVersion or (random.mostSignificantBits and 0x0fffL), random.leastSignificantBits).toString()
}
