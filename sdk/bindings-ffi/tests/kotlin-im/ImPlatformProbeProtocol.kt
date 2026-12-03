// Compile with the generated Kotlin bindings to exercise their JNA callbacks and suspend calls.
import co.mp.sdk.AuthClient
import co.mp.sdk.AuthPrompt
import co.mp.sdk.BindOptions
import co.mp.sdk.EventListener
import co.mp.sdk.ImClient
import co.mp.sdk.ImHistoryQuery
import co.mp.sdk.ImMessageEvent
import co.mp.sdk.ImMessageListener
import co.mp.sdk.ImSendState
import co.mp.sdk.MpConfig
import co.mp.sdk.MpSdkBuilder
import co.mp.sdk.MpWire2Config
import co.mp.sdk.NativeAccountException
import co.mp.sdk.PlatformDeviceSigner
import co.mp.sdk.SdkException
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.security.MessageDigest
import java.util.Base64
import kotlinx.coroutines.delay

private class Messages(private val report: (String, String) -> Unit) : ImMessageListener {
    /** Reports committed messages received from the other independently bound account. */
    override fun onMessage(message: ImMessageEvent) {
        if (!message.outgoing) {
            report("MESSAGE", JSONObject(mapOf(
                "conversation" to message.conversation,
                "seq" to message.convSeq,
                "text" to message.text,
            )).toString())
        }
    }

    /** The five-message catch-up must fit in the listener buffer. */
    override fun onHistoryRequired(skipped: ULong) {
        error("Kotlin IM probe skipped $skipped messages")
    }
}

private class Readiness(private val report: (String, String) -> Unit) : EventListener {
    /** Acknowledges the offline transition from the generated host bridge callback. */
    override fun onEvent(eventJson: String) {
        val vector = JSONObject(eventJson).optJSONObject("payload")?.optJSONObject("vector") ?: return
        if (vector.optString("connection") == "offline" &&
            vector.optString("im") == "recovering"
        ) {
            report("OFFLINE", "")
        }
    }
}

/** Extracts the original bytes supplied by the fixture for its enrolled device. */
internal fun JSONObject.fixtureBytes(field: String): ByteArray {
    val values = getJSONArray(field)
    return ByteArray(values.length()) { values.getInt(it).toByte() }
}

/** Waits for an acknowledged and persisted Wire2 message sequence. */
private suspend fun receipt(client: ImClient, id: String): Long {
    repeat(500) {
        val status = client.sendStatus(id)
        when (status?.state) {
            ImSendState.SENT -> return requireNotNull(status.convSeq)
            ImSendState.REJECTED -> error("Kotlin IM submission rejected")
            ImSendState.QUEUED, null -> delay(20)
        }
    }
    error("Kotlin IM receipt timed out")
}

/** Checks the native developer grants without writing the code or verifier to stdout. */
private suspend fun verifyDeveloperAuth(auth: AuthClient): String {
    try {
        auth.authorize(listOf("profile"), AuthPrompt.NONE).close()
        error("unapproved scope was accepted")
    } catch (error: NativeAccountException.Platform) {
        check(error.code == 3412)
    }
    auth.getUserInfo(emptyList()).use {
        check(it.openid().startsWith("o_"))
        check(it.nickname() == null && it.email() == null && it.phoneNumber() == null)
    }
    val receipt = auth.getAuthorizations().single()
    java.util.UUID.fromString(receipt.id)
    check(receipt.scopes == listOf("im.session") && receipt.grantedAt.isNotEmpty())
    return auth.login().use { login ->
        auth.authorize(listOf("im.session"), AuthPrompt.CONSENT).use { authorization ->
            check(login.grantedScopes() == listOf("openid"))
            check(authorization.grantedScopes() == listOf("im.session"))
            check(login.expiresIn() == 60L && authorization.expiresIn() == 60L)
            check(login.code().isNotEmpty() && authorization.code().isNotEmpty())
            check(login.code() != authorization.code())
            val challenges = listOf(login, authorization).map { grant ->
                val hash = MessageDigest.getInstance("SHA-256").digest(grant.codeVerifier().toByteArray())
                Base64.getUrlEncoder().withoutPadding().encodeToString(hash)
            }
            check(challenges[0] != challenges[1])
            JSONArray(challenges).toString()
        }
    }
}

/** Drives one independent SDK instance through the common native host command protocol. */
internal suspend fun driveImPlatformProbe(
    fixture: JSONObject,
    storage: File,
    noiseKey: ByteArray,
    signer: PlatformDeviceSigner,
    runtime: String,
    readCommand: () -> String,
    sendFrame: (String) -> Unit,
) {
    val reportLock = Any()
    fun report(marker: String, payload: String = "") = synchronized(reportLock) {
        sendFrame("${runtime}_IM_$marker $payload")
    }

    val appId = fixture.getString("app_id")
    val config = MpConfig(
        hostKey = fixture.getString("host_key"),
        hostSecret = fixture.getString("host_secret"),
        baseUrl = fixture.getString("origin"),
        authIssuer = null,
        storageRoot = storage.absolutePath,
        deviceId = "ffi-kotlin-im-probe",
        platform = "android",
        devicePublicKey = fixture.fixtureBytes("signer_public_key"),
        virtualFilePrefix = null,
        im = MpWire2Config(fixture.getString("wire_app_ref"), noiseKey),
    )
    val sdk = MpSdkBuilder(config, signer).use { it.build() }
    try {
        val plan = sdk.prepareLaunch(appId)
        check(plan.allowed)
        val ticket = requireNotNull(plan.ticket)
        sdk.verifyLaunchTicket(ticket, appId)
        val app = sdk.bindApp(appId, BindOptions(ticket, fixture.getString("host_user_token")))
        val auth = if (runtime == "KOTLIN") app.auth() else null
        auth?.let { report("DEVELOPER_AUTH", verifyDeveloperAuth(it)) }
        val messages = app.subscribeImMessages(Messages(::report))
        val metadata = JSONObject(mapOf(
            "v" to 1, "appId" to appId, "ticket" to ticket,
            "rid" to fixture.getString("bridge_request_id"),
        ))
        sdk.bridgeInvoke("MPUpdate", "MPUpdate.watch", JSONObject().put("__mp", metadata).toString(), appId)
        val readiness = sdk.bridgeSubscribe("MPUpdate", ticket, Readiness(::report), appId)
        var client = app.im()
        report("READY")

        val latest = ImHistoryQuery(null, null, null, 5)
        var loggedOut = false
        while (true) {
            val command = JSONObject(readCommand())
            when (command.getString("action")) {
                "send" -> {
                    val id = command.getString("id")
                    client.send(command.getString("conversation"), id, command.getString("text"))
                    report("SENT", receipt(client, id).toString())
                }
                "reconnect" -> client = app.im()
                "history" -> {
                    val history = client.history(command.getString("conversation"), latest)
                    report("HISTORY", JSONArray(history.messages.map { it.convSeq }).toString())
                }
                "revoke" -> {
                    val account = requireNotNull(auth)
                    account.revokeAuthorization(account.getAuthorizations().single().id)
                    report("AUTHORIZATION_REVOKED")
                }
                "logout" -> {
                    sdk.onHostLogout()
                    auth?.use {
                        try {
                            it.login().close()
                            error("logged-out Kotlin auth handle could still request a grant")
                        } catch (error: NativeAccountException.Platform) {
                            check(error.code == 9010)
                            report("DEVELOPER_AUTH_CLOSED")
                        }
                    }
                    try {
                        client.history(command.getString("conversation"), latest)
                        error("logged-out Kotlin IM handle could still read history")
                    } catch (_: SdkException.ApiException) {
                        loggedOut = true
                    }
                    report("LOGOUT")
                }
                "unbind" -> break
                else -> error("unknown Kotlin IM fixture command")
            }
        }
        readiness.cancel()
        messages.cancel()
        if (!loggedOut) {
            sdk.unbindApp(appId, true)
        }
    } finally {
        sdk.shutdown()
        sdk.close()
    }
}
