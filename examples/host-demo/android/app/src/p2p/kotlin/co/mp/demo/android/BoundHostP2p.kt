package co.mp.demo.android

import android.content.Context
import co.mp.sdk.AppSession
import co.mp.sdk.BindOptions
import co.mp.sdk.MpAndroidRuntime
import co.mp.sdk.MpSdk
import co.mp.sdk.P2pClient
import co.mp.sdk.P2pConnection
import co.mp.sdk.P2pPeerId
import co.mp.sdk.P2pSendReceipt
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File

/** Owns the approved native launch and the current authenticated peer link. */
internal class BoundHostP2p private constructor(
    private val sdk: MpSdk,
    private val app: AppSession,
    val client: P2pClient,
) {
    private var connection: P2pConnection? = null

    /** Replaces the active peer link after the new link opens. */
    suspend fun connect(peer: P2pPeerId) {
        val next = client.connect(peer)
        val previous = connection
        connection = next
        previous?.close()
    }

    /** Transports the caller's already protected bytes using the current peer. */
    suspend fun send(encoded: String): P2pSendReceipt {
        val link = checkNotNull(connection)
        val payload = P2pDemoPayload.decode(encoded)
        return try {
            link.send(payload)
        } finally {
            payload.fill(0)
        }
    }

    /** Unbinds the app, revokes its launch, and releases native resources. */
    suspend fun close() = withContext(NonCancellable) {
        sdk.use {
            try {
                app.use {
                    client.use {
                        try {
                            connection?.close()
                            connection = null
                        } finally {
                            sdk.unbindApp(app.appId(), keepData = true)
                        }
                    }
                }
            } finally {
                sdk.shutdown()
            }
        }
    }

    companion object {
        private val runtimeLock = Any()

        /** Validates a launch and obtains its own capability-gated typed P2P client. */
        suspend fun open(context: Context, profile: JSONObject, storage: File): BoundHostP2p {
            val requestedApp = profile.getString("app_id")
            synchronized(runtimeLock) {
                check(MpAndroidRuntime.initialize(context).initialized) { "Android native runtime unavailable" }
            }
            val sdk = buildLocalHostSdk(context, profile, storage)
            var issuedApp: String? = null
            var issuedTicket: String? = null
            var bound: AppSession? = null
            try {
                val plan = sdk.prepareLaunch(requestedApp)
                check(plan.allowed)
                val canonical = requireNotNull(plan.appId)
                val ticket = requireNotNull(plan.ticket)
                issuedApp = canonical
                issuedTicket = ticket
                sdk.verifyLaunchTicket(ticket, canonical)
                val app = sdk.bindApp(canonical, BindOptions(ticket, profile.getString("host_user_token")))
                bound = app
                return BoundHostP2p(sdk, app, app.p2p())
            } catch (failure: Exception) {
                withContext(NonCancellable) {
                    runCatching {
                        sdk.use {
                            try {
                                val app = bound
                                val canonical = issuedApp
                                val ticket = issuedTicket
                                if (app != null) {
                                    app.use { sdk.unbindApp(it.appId(), keepData = true) }
                                } else if (canonical != null && ticket != null) {
                                    sdk.closeLaunchTicket(ticket, canonical)
                                }
                            } finally {
                                sdk.shutdown()
                            }
                        }
                    }.exceptionOrNull()?.let(failure::addSuppressed)
                }
                throw failure
            }
        }
    }
}
