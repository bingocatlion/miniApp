// Compile with the generated Kotlin bindings to exercise their JNA callbacks and suspend calls.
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
import co.mp.sdk.PlatformDeviceSigner
import co.mp.sdk.SdkException
import com.fasterxml.jackson.databind.JsonNode
import com.fasterxml.jackson.databind.ObjectMapper
import java.nio.file.Files
import java.security.KeyFactory
import java.security.Signature
import java.security.spec.EdECPrivateKeySpec
import java.security.spec.NamedParameterSpec
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking

private val json = ObjectMapper()

private class Signer(seed: ByteArray) : PlatformDeviceSigner {
    private val identity = KeyFactory.getInstance("Ed25519")
        .generatePrivate(EdECPrivateKeySpec(NamedParameterSpec.ED25519, seed))

    /** Signs the platform proof with the device enrolled by the isolated test. */
    override fun signDevice(input: ByteArray): ByteArray {
        val signature = Signature.getInstance("Ed25519")
        signature.initSign(identity)
        signature.update(input)
        return signature.sign()
    }
}

private class Messages : ImMessageListener {
    /** Reports committed messages received from the other independently bound account. */
    override fun onMessage(message: ImMessageEvent) {
        if (!message.outgoing) {
            report("MESSAGE", json.writeValueAsString(mapOf(
                "conversation" to message.conversation,
                "seq" to message.convSeq,
                "text" to message.text,
            )))
        }
    }

    /** The five-message catch-up must fit in the listener buffer. */
    override fun onHistoryRequired(skipped: ULong) {
        error("Kotlin IM probe skipped $skipped messages")
    }
}

private class Readiness : EventListener {
    /** Acknowledges the offline transition from the generated host bridge callback. */
    override fun onEvent(eventJson: String) {
        val vector = json.readTree(eventJson).path("payload").path("vector")
        if (vector.path("connection").asText() == "offline" &&
            vector.path("im").asText() == "recovering"
        ) {
            report("OFFLINE")
        }
    }
}

/** Reads an isolated command frame without echoing the supplied credentials. */
private fun readFrame(): JsonNode = json.readTree(readln())

/** Extracts the original bytes supplied by the fixture for its enrolled device. */
private fun JsonNode.bytes(field: String): ByteArray =
    required(field).map { it.intValue().toByte() }.toByteArray()

/** Sends an atomic stdout frame from the command loop or a callback thread. */
@Synchronized
private fun report(marker: String, payload: String = "") {
    System.out.println("KOTLIN_IM_$marker $payload")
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

/** Drives one process from the common native host contract. */
fun main() = runBlocking {
    val fixture = readFrame()
    val appId = fixture.required("app_id").asText()
    val storage = Files.createTempDirectory("mp-kotlin-im-probe-").toFile()
    try {
        val config = MpConfig(
            hostKey = fixture.required("host_key").asText(),
            hostSecret = fixture.required("host_secret").asText(),
            baseUrl = fixture.required("origin").asText(),
            authIssuer = null,
            storageRoot = storage.absolutePath,
            deviceId = "ffi-kotlin-im-probe",
            platform = "android",
            devicePublicKey = fixture.bytes("signer_public_key"),
            virtualFilePrefix = null,
            im = MpWire2Config(fixture.required("wire_app_ref").asText(), fixture.bytes("noise_key")),
        )
        val sdk = MpSdkBuilder(config, Signer(fixture.bytes("signer_seed"))).build()
        try {
            val plan = sdk.prepareLaunch(appId)
            check(plan.allowed)
            val ticket = requireNotNull(plan.ticket)
            sdk.verifyLaunchTicket(ticket, appId)
            val app = sdk.bindApp(appId, BindOptions(ticket, fixture.required("host_user_token").asText()))
            val messages = app.subscribeImMessages(Messages())
            val metadata = mapOf(
                "v" to 1, "appId" to appId, "ticket" to ticket,
                "rid" to fixture.required("bridge_request_id").asText(),
            )
            sdk.bridgeInvoke("MPUpdate", "MPUpdate.watch", json.writeValueAsString(mapOf("__mp" to metadata)), appId)
            val readiness = sdk.bridgeSubscribe("MPUpdate", ticket, Readiness(), appId)
            var client = app.im()
            report("READY")

            val latest = ImHistoryQuery(null, null, null, 5)
            var loggedOut = false
            while (true) {
                val command = readFrame()
                when (command.required("action").asText()) {
                    "send" -> {
                        val id = command.required("id").asText()
                        client.send(command.required("conversation").asText(), id, command.required("text").asText())
                        report("SENT", receipt(client, id).toString())
                    }
                    "reconnect" -> client = app.im()
                    "history" -> {
                        val history = client.history(command.required("conversation").asText(), latest)
                        report("HISTORY", json.writeValueAsString(history.messages.map { it.convSeq }))
                    }
                    "logout" -> {
                        sdk.onHostLogout()
                        try {
                            client.history(command.required("conversation").asText(), latest)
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
        }
    } finally {
        storage.deleteRecursively()
    }
}
