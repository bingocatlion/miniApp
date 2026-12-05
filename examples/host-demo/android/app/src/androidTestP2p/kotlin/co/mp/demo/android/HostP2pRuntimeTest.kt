package co.mp.demo.android

import android.app.Instrumentation
import android.content.Intent
import android.os.Bundle
import android.system.Os
import android.util.Log
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import co.mp.sdk.P2pDelivery
import co.mp.sdk.P2pPeerId
import co.mp.sdk.P2pPeerState
import co.mp.sdk.P2pPeerSubscription
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.json.JSONObject
import org.junit.Test
import org.junit.runner.RunWith
import java.io.BufferedReader
import java.io.File
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.UUID

@RunWith(AndroidJUnit4::class)
class HostP2pRuntimeTest {
    /** Runs the three bound-device lifetimes driven by the disposable PostgreSQL fixture. */
    @Test
    fun shouldMoveOpaqueBytesThroughBoundNativeP2p() = runBlocking(Dispatchers.IO) {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val receiverScreen = InstrumentationRegistry.getArguments().getString("mp.p2p.receiver_screen") == "1"
        checkDemoEntry(instrumentation)
        val screenProfile = File(context.filesDir, "p2p-host.json")
        val screenStorage = File(context.filesDir, "p2p-storage")
        if (receiverScreen) {
            check(!screenProfile.exists() && !screenStorage.exists()) { "Receiver screen requires an isolated demo install" }
        }
        val directory = File(context.cacheDir, "p2p-probe-${UUID.randomUUID()}")
        check(directory.mkdir())
        val certificate = File(directory, "fixture-ca.pem")
        val originalTrust = Os.getenv("SSL_CERT_FILE")
        try {
            ServerSocket(0, 3, InetAddress.getByName("127.0.0.1")).use { server ->
                server.soTimeout = 90_000
                instrumentation.sendStatus(2, Bundle().apply {
                    putString("MP_ANDROID_P2P_PROBE_PORT", server.localPort.toString())
                })
                coroutineScope {
                    repeat(3) { index ->
                        val socket = server.accept().apply { soTimeout = 45_000 }
                        launch {
                            socket.use { serveHost(instrumentation, it, File(directory, "peer-$index"), certificate, receiverScreen) }
                        }
                    }
                }
            }
        } finally {
            if (originalTrust == null) Os.unsetenv("SSL_CERT_FILE") else Os.setenv("SSL_CERT_FILE", originalTrust, true)
            directory.deleteRecursively()
            if (receiverScreen) {
                screenProfile.delete()
                screenStorage.deleteRecursively()
            }
        }
    }

    /** Checks that the opt-in APK exposes the native demo entry and required controls. */
    private fun checkDemoEntry(instrumentation: Instrumentation) {
        val context = instrumentation.targetContext
        val main = instrumentation.startActivitySync(
            Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        ) as MainActivity
        val monitor = instrumentation.addMonitor(P2pActivity::class.java.name, null, false)
        try {
            instrumentation.runOnMainSync {
                val root = main.findViewById<android.view.ViewGroup>(android.R.id.content)
                    .getChildAt(0) as LinearLayout
                val controls = (0 until root.childCount).map { root.getChildAt(it) as Button }
                check(controls.any { it.text == "宿主内 IM" })
                check(controls.single { it.text == "宿主内 P2P" }.performClick())
            }
            val screen = checkNotNull(monitor.waitForActivityWithTimeout(10_000)) as P2pActivity
            try {
                instrumentation.runOnMainSync {
                    check(screen.findViewById<TextView>(R.id.p2p_status).text == "请配置本机 P2P 宿主")
                    check(screen.findViewById<Button>(R.id.p2p_listen).performClick())
                    check(screen.findViewById<TextView>(R.id.p2p_status).text == "请先绑定 P2P 会话")
                }
            } finally {
                instrumentation.runOnMainSync { screen.finish() }
            }
        } finally {
            instrumentation.removeMonitor(monitor)
            instrumentation.runOnMainSync { main.finish() }
            instrumentation.waitForIdleSync()
        }
    }

    /** Exposes one generated Kotlin binding instance through the fixture's command stream. */
    private suspend fun serveHost(
        instrumentation: Instrumentation,
        socket: Socket,
        storage: File,
        certificate: File,
        receiverScreen: Boolean,
    ) {
        val context = instrumentation.targetContext
        val input = socket.getInputStream().bufferedReader()
        val output = socket.getOutputStream().bufferedWriter()
        fun report(value: String) {
            output.write("BOUND_P2P_$value")
            output.newLine()
            output.flush()
        }
        var action = "profile"
        try {
            val profile = JSONObject(checkNotNull(input.readLine()))
            installTrust(certificate, profile.remove("tls_certificate") as String)
            if (profile.optBoolean("p2p_receiver_screen")) {
                check(receiverScreen) { "Receiver screen was not enabled by the instrumentation runner" }
                action = "receiver_screen"
                serveReceiverScreen(instrumentation, profile, input, ::report)
                return
            }
            action = "bind"
            val host = BoundHostP2p.open(context, profile, storage)
            var watch: P2pPeerSubscription? = null
            try {
                action = "discover_before_listen"
                host.client.discover()
                action = "listen"
                val peer = host.client.listen()
                check(host.client.listen() == peer)
                report("LISTENER ${peer.toJson()}")
                while (true) {
                    val command = JSONObject(checkNotNull(input.readLine()))
                    action = command.getString("action")
                    when (action) {
                        "peer_event" -> {
                            val subscription = watch ?: host.client.onPeer().also { watch = it }
                            val event = withTimeout(20_000) { subscription.next() }
                            val found = command.getBoolean("found")
                            check(event.state == if (found) P2pPeerState.FOUND else P2pPeerState.LOST)
                            check(event.peer.id == command.peer())
                            report("PEER_EVENT $found")
                        }
                        "send" -> {
                            val other = command.peer()
                            check(host.client.discover().any { it.id == other && !it.sameUser })
                            host.connect(other)
                            val receipt = host.send(sample(0x6e))
                            check(receipt.delivery == P2pDelivery.SENT)
                            report("SENT ${receipt.traceId}")
                        }
                        "receive" -> {
                            val trace = receiveDirect(host, command.peer())
                            report("RECEIVED $trace")
                        }
                        "send_offline" -> {
                            val receipt = host.send(sample(0x71))
                            check(receipt.delivery == P2pDelivery.QUEUED)
                            report("QUEUED ${receipt.traceId}")
                        }
                        "check_mailbox_empty" -> {
                            checkEmptyMailbox(host)
                            report("MAILBOX_EMPTY")
                        }
                        "sync_mailbox" -> {
                            val trace = command.getString("trace_id")
                            verifyMailbox(host, trace)
                            report("MAILBOX_SYNC $trace")
                        }
                        "unbind" -> break
                        else -> error("Unsupported P2P fixture action")
                    }
                }
            } finally {
                try {
                    watch?.use { it.cancel() }
                } finally {
                    host.close()
                }
            }
        } catch (failure: Throwable) {
            val diagnostic = "action=$action failure=${failure.javaClass.simpleName}"
            Log.e("HostP2pProbe", diagnostic)
            runCatching { report("ERROR $diagnostic") }
            throw AssertionError("Native P2P fixture $diagnostic")
        }
    }

    /** Drives the actual receiver screen through bind, listen, direct read, and reopened mailbox confirmation. */
    private suspend fun serveReceiverScreen(
        instrumentation: Instrumentation,
        profile: JSONObject,
        commands: BufferedReader,
        report: (String) -> Unit,
    ) {
        val context = instrumentation.targetContext
        File(context.filesDir, "p2p-host.json").writeText(profile.toString())
        val screen = instrumentation.startActivitySync(
            Intent(context, P2pActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        ) as P2pActivity
        try {
            press(instrumentation, screen, R.id.p2p_open)
            awaitStatus(instrumentation, screen) { it == "已绑定" }
            press(instrumentation, screen, R.id.p2p_listen)
            val listening = awaitStatus(instrumentation, screen) { it.startsWith("已监听 ") }
            report("LISTENER ${JSONObject.quote(listening.removePrefix("已监听 "))}")
            while (true) {
                val command = JSONObject(checkNotNull(commands.readLine()))
                when (command.getString("action")) {
                    "receive" -> {
                        val trace = receiveOnScreen(instrumentation, screen, command.peer())
                        report("RECEIVED $trace")
                    }
                    "sync_mailbox" -> {
                        val trace = command.getString("trace_id")
                        confirmMailboxOnScreen(instrumentation, screen, trace)
                        report("MAILBOX_SYNC $trace")
                    }
                    "unbind" -> break
                    else -> error("Unsupported P2P receiver screen action")
                }
            }
        } finally {
            withContext(NonCancellable) {
                try {
                    press(instrumentation, screen, R.id.p2p_close)
                    awaitStatus(instrumentation, screen) { it == "已关闭" }
                } finally {
                    onMain(instrumentation) { screen.finish() }
                }
            }
        }
    }

    /** Matches the authenticated sender, trace, and opaque payload rendered by the direct-receive action. */
    private suspend fun receiveOnScreen(
        instrumentation: Instrumentation,
        screen: P2pActivity,
        from: P2pPeerId,
    ): String = withTimeout(15_000) {
        var status: String
        do {
            press(instrumentation, screen, R.id.p2p_receive)
            status = awaitStatus(instrumentation, screen) { it.endsWith("条直连消息") }
            if (status == "收到 0 条直连消息") delay(30)
        } while (status == "收到 0 条直连消息")
        check(status == "收到 1 条直连消息")
        val contents = rows(instrumentation, screen, R.id.p2p_direct_results).single().split('\n')
        check(contents.size == 3 && contents[1] == from.endpointId && contents[2] == sample(0x6e))
        contents[0]
    }

    /** Reads the same mailbox item twice before confirming it and verifies the following read is empty. */
    private suspend fun confirmMailboxOnScreen(instrumentation: Instrumentation, screen: P2pActivity, trace: String) {
        repeat(2) {
            press(instrumentation, screen, R.id.p2p_mailbox)
            awaitStatus(instrumentation, screen) { it == "邮箱 1 条待确认" }
            check(rows(instrumentation, screen, R.id.p2p_mailbox_results) == listOf("$trace\n${sample(0x71)}"))
        }
        press(instrumentation, screen, R.id.p2p_ack)
        awaitStatus(instrumentation, screen) { it == "已确认 1 条，已处理 0 条" }
        check(rows(instrumentation, screen, R.id.p2p_mailbox_results).isEmpty())
        press(instrumentation, screen, R.id.p2p_mailbox)
        awaitStatus(instrumentation, screen) { it == "邮箱 0 条待确认" }
        check(rows(instrumentation, screen, R.id.p2p_mailbox_results).isEmpty())
    }

    /** Waits for the main thread to publish a completed action instead of blocking it. */
    private suspend fun awaitStatus(
        instrumentation: Instrumentation,
        screen: P2pActivity,
        ready: (String) -> Boolean,
    ): String = withTimeout(12_000) {
        var status: String
        do {
            delay(20)
            status = onMain(instrumentation) { screen.findViewById<TextView>(R.id.p2p_status).text.toString() }
            check(status != "操作失败，请重试") { "P2P receiver screen action failed" }
        } while (!ready(status))
        status
    }

    /** Fires a native screen action on the main Looper. */
    private fun press(instrumentation: Instrumentation, screen: P2pActivity, id: Int) = onMain(instrumentation) {
        check(screen.findViewById<Button>(id).performClick())
    }

    /** Copies the displayed result rows without accessing the session handles. */
    private fun rows(instrumentation: Instrumentation, screen: P2pActivity, id: Int): List<String> = onMain(instrumentation) {
        val container = screen.findViewById<LinearLayout>(id)
        (0 until container.childCount).map { (container.getChildAt(it) as TextView).text.toString() }
    }

    /** Captures UI assertions on the instrumentation thread. */
    private fun <T> onMain(instrumentation: Instrumentation, action: () -> T): T {
        var result: Result<T>? = null
        instrumentation.runOnMainSync { result = runCatching(action) }
        return checkNotNull(result).getOrThrow()
    }

    /** Uses the same test TLS root while all three sessions live in one process. */
    private fun installTrust(certificate: File, pem: String) = synchronized(certificate) {
        if (certificate.exists()) {
            check(certificate.readText() == pem)
        } else {
            certificate.writeText(pem)
            Os.setenv("SSL_CERT_FILE", certificate.absolutePath, true)
        }
    }

    /** Verifies the authenticated sender and exact bytes at the native receive boundary. */
    private suspend fun receiveDirect(host: BoundHostP2p, from: P2pPeerId): String = withTimeout(15_000) {
        while (true) {
            val messages = host.client.receive()
            if (messages.isNotEmpty()) {
                val message = messages.single()
                check(message.endpointId == from.endpointId)
                check(P2pDemoPayload.encode(message.encryptedPayload) == sample(0x6e))
                return@withTimeout message.traceId
            }
            delay(30)
        }
        error("Listener did not receive a message")
    }

    /** Verifies repeated reads, actual deletion, idempotence, and an empty final batch. */
    private suspend fun verifyMailbox(host: BoundHostP2p, trace: String) {
        host.client.mailboxSync(10u).use { first ->
            host.client.mailboxSync(10u).use { repeat ->
                check(first.received() == 1u && repeat.received() == 1u)
                val item = first.items().single()
                check(item.traceId == trace)
                check(P2pDemoPayload.encode(item.encryptedPayload) == sample(0x71))
                check(repeat.items().single().itemId == item.itemId)
                check(repeat.acknowledge().deletedItemIds == listOf(item.itemId))
                check(first.acknowledge().missingItemIds == listOf(item.itemId))
            }
        }
        checkEmptyMailbox(host)
    }

    /** Asserts both the native count and the exact returned item list are empty. */
    private suspend fun checkEmptyMailbox(host: BoundHostP2p) {
        host.client.mailboxSync(10u).use { empty ->
            check(empty.received() == 0u && empty.items().isEmpty())
        }
    }

    /** Uses the shared deterministic opaque fixture bytes without a custom envelope. */
    private fun sample(value: Byte): String = P2pDemoPayload.encode(ByteArray(1024) { value })

    /** Encodes the typed listener identity for the Rust driver. */
    private fun P2pPeerId.toJson(): JSONObject = JSONObject()
        .put("app_id", appId)
        .put("account_id", accountId)
        .put("device_id", deviceId)
        .put("endpoint_id", endpointId)

    /** Restores the exact address reported by the other enrolled device. */
    private fun JSONObject.peer(): P2pPeerId = getJSONObject("peer").let {
        P2pPeerId(it.getLong("app_id"), it.getLong("account_id"), it.getLong("device_id"), it.getString("endpoint_id"))
    }
}
