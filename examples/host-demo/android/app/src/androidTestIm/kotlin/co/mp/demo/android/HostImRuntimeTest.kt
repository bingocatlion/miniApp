package co.mp.demo.android

import android.app.Instrumentation
import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.os.Bundle
import android.system.Os
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.TextView
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.Until
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.UUID

@RunWith(AndroidJUnit4::class)
class HostImRuntimeTest {
    /** Drives isolated Activities with the real Auth, PostgreSQL and Wire2 fixture. */
    @Test
    fun shouldExchangeOnlineAndOfflineMessagesThroughHostScreens() = runBlocking(Dispatchers.IO) {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val hostCount = InstrumentationRegistry.getArguments().getString("mp.im.host_count")?.toInt() ?: 2
        require(hostCount in 1..2)
        val root = File(instrumentation.targetContext.cacheDir, "im-ca-${UUID.randomUUID()}")
        val originalTrust = Os.getenv("SSL_CERT_FILE")
        try {
            ServerSocket(0, 2, InetAddress.getByName("127.0.0.1")).use { server ->
                server.soTimeout = 45_000
                instrumentation.sendStatus(2, Bundle().apply {
                    putString("MP_ANDROID_IM_PROBE_PORT", server.localPort.toString())
                })
                coroutineScope {
                    repeat(hostCount) {
                        val socket = server.accept().apply { soTimeout = 45_000 }
                        launch {
                            socket.use { serveHost(instrumentation, it, root) }
                        }
                    }
                }
            }
        } finally {
            if (originalTrust == null) Os.unsetenv("SSL_CERT_FILE") else Os.setenv("SSL_CERT_FILE", originalTrust, true)
            root.delete()
        }
    }

    /** Provisions one real enrolled account before clicking the production screen's connect action. */
    private suspend fun serveHost(instrumentation: Instrumentation, socket: Socket, certificate: File) {
        val input = socket.getInputStream().bufferedReader()
        val output = socket.getOutputStream().bufferedWriter()
        val fixture = JSONObject(checkNotNull(input.readLine()))
        synchronized(certificate) {
            val pem = fixture.remove("tls_certificate") as String
            if (certificate.exists()) {
                check(certificate.readText() == pem)
            } else {
                certificate.writeText(pem)
                Os.setenv("SSL_CERT_FILE", certificate.absolutePath, true)
            }
        }
        val context = instrumentation.targetContext
        val pushProbe = fixture.optBoolean("android_push_ui")
        val directory = if (pushProbe) context.filesDir else File(context.cacheDir, "im-fixture-${UUID.randomUUID()}")
        check(directory.isDirectory || directory.mkdir())
        val profileFile = File(directory, "im-host.json")
        check(profileFile.createNewFile()) { "the Android test must own its host profile" }
        profileFile.writeText(fixture.toString())
        val monitor = if (pushProbe) instrumentation.addMonitor(ImActivity::class.java.name, null, false) else null
        val intent = Intent(context, ImActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (!pushProbe) {
            intent.addFlags(Intent.FLAG_ACTIVITY_MULTIPLE_TASK).putExtra(IM_PROFILE, directory.name)
        }
        var activity = instrumentation.startActivitySync(intent) as ImActivity
        var ui = Screen(instrumentation, activity)
        fun report(kind: String, payload: String = "") = synchronized(output) {
            output.write("ANDROID_IM_$kind $payload")
            output.newLine()
            output.flush()
        }
        try {
            ui.click(R.id.im_connect)
            ui.waitForText(R.id.im_connection) { it == "在线" }
            report("READY")
            coroutineScope {
                val observer = launch {
                    var offline = false
                    val delivered = mutableSetOf<Long>()
                    while (true) {
                        val current = ui.text(R.id.im_connection) == "已断开，可重连"
                        if (current && !offline) report("OFFLINE")
                        offline = current
                        ui.rows().forEach { row ->
                            if (!row.outgoing && delivered.add(row.sequence)) {
                                report("MESSAGE", JSONObject()
                                    .put("conversation", row.conversation)
                                    .put("seq", row.sequence)
                                    .put("text", row.text).toString())
                            }
                        }
                        delay(30)
                    }
                }
                try {
                    while (true) {
                        val command = JSONObject(checkNotNull(input.readLine()))
                        when (command.getString("action")) {
                            "send" -> {
                                ui.type(R.id.im_conversation, command.getString("conversation"))
                                ui.type(R.id.im_message, command.getString("text"))
                                ui.click(R.id.im_send)
                                val result = ui.waitForText(R.id.im_receipt) { it.startsWith("已发送 #") }
                                report("SENT", result.substringAfter('#'))
                            }
                            "reconnect" -> {
                                ui.click(R.id.im_connect)
                                ui.waitForText(R.id.im_connection) { it == "在线" }
                            }
                            "history" -> {
                                ui.type(R.id.im_conversation, command.getString("conversation"))
                                ui.click(R.id.im_history)
                                ui.waitForText(R.id.im_receipt) { it == "已读历史 $IM_HISTORY_PAGE_SIZE 条" }
                                val sequences = ui.rows().takeLast(IM_HISTORY_PAGE_SIZE).asReversed().map { it.sequence }
                                report("HISTORY", JSONArray(sequences).toString())
                            }
                            "background-for-push" -> {
                                check(pushProbe)
                                observer.cancelAndJoin()
                                ui.click(R.id.im_enable_notifications)
                                val device = UiDevice.getInstance(instrumentation)
                                device.wait(Until.findObject(By.res("com.android.permissioncontroller", "permission_allow_button")), 3_000)?.click()
                                ui.waitForText(R.id.im_receipt) { it == "系统通知已启用" }
                                check(device.pressHome())
                                check(device.wait(Until.gone(By.res(context.packageName, "im_connect")), 5_000))
                                report("PUSH_BACKGROUNDED")
                            }
                            "open-push" -> {
                                check(pushProbe)
                                postNotificationAndClick(instrumentation, command.getString("session_ref"))
                                activity = (monitor?.lastActivity as? ImActivity) ?: activity
                                ui = Screen(instrumentation, activity)
                                ui.waitForText(R.id.im_receipt) { it == "已打开通知中的私聊" }
                                val rows = ui.rows().takeLast(IM_HISTORY_PAGE_SIZE)
                                check(rows.map { it.text } == (1..5).map { "android-offline-$it" })
                                report("PUSH_OPENED", JSONArray(rows.map { it.sequence }).toString())
                            }
                            "logout" -> {
                                ui.click(R.id.im_logout)
                                ui.waitForText(R.id.im_connection) { it == "已退出" }
                                check(ui.rows().isEmpty())
                                check(ui.text(R.id.im_message).isBlank())
                                report("LOGOUT")
                            }
                            "unbind" -> break
                            else -> error("Unsupported IM fixture action")
                        }
                    }
                } finally {
                    observer.cancelAndJoin()
                }
            }
        } finally {
            instrumentation.runOnMainSync { activity.finish() }
            instrumentation.waitForIdleSync()
            if (monitor != null) instrumentation.removeMonitor(monitor)
            profileFile.delete()
            if (!pushProbe) directory.deleteRecursively()
        }
    }

    /** Posts the real launcher intent and opens it through the Android notification shade. */
    private fun postNotificationAndClick(instrumentation: Instrumentation, reference: String) {
        val context = instrumentation.targetContext
        val launcher = Intent(context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
            .putExtra("type", "im")
            .putExtra("session_ref", reference)
        val pending = PendingIntent.getActivity(context, 33, launcher, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val notification = Notification.Builder(context, "host-im")
            .setSmallIcon(android.R.drawable.ic_dialog_email)
            .setContentTitle("New message")
            .setContentIntent(pending)
            .setAutoCancel(true)
            .build()
        context.getSystemService(NotificationManager::class.java).notify(33, notification)
        val device = UiDevice.getInstance(instrumentation)
        check(device.openNotification())
        checkNotNull(device.wait(Until.findObject(By.text("New message")), 8_000)).click()
        check(device.wait(Until.hasObject(By.res(context.packageName, "im_connect")), 8_000))
    }

    /** Reads and actuates real Android views on the UI thread. */
    private class Screen(private val instrumentation: Instrumentation, private val activity: ImActivity) {
        fun click(id: Int) = onMain { check(activity.findViewById<Button>(id).performClick()) }

        fun type(id: Int, text: String) = onMain { activity.findViewById<EditText>(id).setText(text) }

        fun text(id: Int): String = onMain { activity.findViewById<TextView>(id).text.toString() }

        fun rows(): List<ImActivity.Row> = onMain {
            val list = activity.findViewById<LinearLayout>(R.id.im_transcript)
            List(list.childCount) { index ->
                val view = list.getChildAt(index) as TextView
                val row = view.tag as ImActivity.Row
                check(view.text.endsWith(row.text.orEmpty()))
                row
            }
        }

        /** Bounds waiting for a UI state and reports only the last state label on failure. */
        suspend fun waitForText(id: Int, matches: (String) -> Boolean): String {
            var current = text(id)
            try {
                withTimeout(15_000) {
                    while (!matches(current)) {
                        delay(30)
                        current = text(id)
                    }
                }
            } catch (failure: kotlinx.coroutines.TimeoutCancellationException) {
                throw AssertionError("IM screen did not reach the expected state (last label: $current)", failure)
            }
            return current
        }

        /** Returns the result after the main-thread operation completes. */
        private fun <T> onMain(operation: () -> T): T {
            var result: Result<T>? = null
            instrumentation.runOnMainSync { result = runCatching(operation) }
            return checkNotNull(result).getOrThrow()
        }
    }
}
