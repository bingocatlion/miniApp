package co.mp.demo.android

import android.app.Activity
import android.app.Instrumentation
import android.content.Intent
import android.os.Looper
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.Until
import co.mp.sdk.MpConfig
import co.mp.sdk.PlatformDeviceSigner
import co.mp.sdk.dimina.MpPlatform
import com.didi.dimina.Dimina
import com.didi.dimina.bean.MiniProgram
import com.didi.dimina.core.MiniApp
import com.didi.dimina.ui.container.DiminaActivity
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeout
import org.bouncycastle.crypto.params.Ed25519PrivateKeyParameters
import org.bouncycastle.crypto.signers.Ed25519Signer
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.net.URI
import java.security.SecureRandom
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

/** Exercises the app ID supplied by the real Dimina worker at the Android registry boundary. */
@RunWith(AndroidJUnit4::class)
class HostBridgeAppIdTest {
    /** The same authorized ticket succeeds in its own worker and fails in a different worker. */
    @Test
    fun shouldRejectValidTicketFromForeignDiminaWorker() = runBlocking {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val origin = URI(InstrumentationRegistry.getArguments().getString("mp_bd03_origin"))
        require(origin.scheme == "http" && origin.host == "127.0.0.1" && origin.port in 1..65535)
        val storage = File(context.cacheDir, "bd03-${System.nanoTime()}")
        check(storage.mkdir())
        val host = instrumentation.startActivitySync(
            Intent(context, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK),
        )
        val platform = withTimeout(15_000) { initPlatform(origin, storage) }
        var dimina: Dimina? = null
        try {
            instrumentation.runOnMainSync {
                dimina = Dimina.init(context, Dimina.DiminaConfig.Builder().build()).also(platform::registerExtModules)
            }
            val container = checkNotNull(dimina)
            assertTrue(MiniApp.getInstance().getAvailableApis().contains("MPAuth.__hello"))
            val sdk = platform.sdk()
            val plan = sdk.prepareLaunch(APP_A)
            check(plan.allowed)
            assertEquals(APP_A, plan.appId)
            val ticket = requireNotNull(plan.ticket)
            sdk.verifyLaunchTicket(ticket, APP_A)

            val device = UiDevice.getInstance(instrumentation)
            startProbe(instrumentation, host, container, APP_A, ticket)
            val admitted = readReceipt(device)
            assertEquals("success", admitted.getString("callback"))
            assertEquals(1, admitted.getInt("bridge_version"))
            assertEquals("android", admitted.getString("platform"))
            dismissReceipt(device)

            startProbe(instrumentation, host, container, APP_B, ticket)
            val rejected = readReceipt(device)
            assertEquals("fail", rejected.getString("callback"))
            assertEquals(1302, rejected.getInt("errCode"))
            assertEquals(1302, rejected.getInt("code"))
            assertEquals("error.tenant.access_denied", rejected.getString("error_key"))
            assertEquals(REQUEST_ID, rejected.getString("request_id"))
            assertEquals("ticket_mismatch", rejected.getString("reason"))
            assertEquals(false, rejected.getBoolean("retryable"))
            sdk.verifyLaunchTicket(ticket, APP_A)
            sdk.closeLaunchTicket(ticket, APP_A)
        } finally {
            instrumentation.runOnMainSync {
                dimina?.closeMiniProgram(APP_B)
                dimina?.closeMiniProgram(APP_A)
                host.finish()
            }
            platform.close()
        }
    }

    /** Builds the real native platform and verifies the platform callback runs on Android's main Looper. */
    private suspend fun initPlatform(origin: URI, storage: File): MpPlatform = suspendCancellableCoroutine { pending ->
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val key = Ed25519PrivateKeyParameters(SecureRandom())
        val config = MpConfig(
            hostKey = "hk_${"A".repeat(24)}",
            hostSecret = "A".repeat(43),
            baseUrl = origin.toASCIIString(),
            authIssuer = null,
            storageRoot = storage.absolutePath,
            deviceId = "android-bd03-fixture",
            platform = "android",
            devicePublicKey = key.generatePublicKey().encoded,
            virtualFilePrefix = null,
            im = null,
        )
        val signer = object : PlatformDeviceSigner {
            override fun signDevice(input: ByteArray): ByteArray = Ed25519Signer().run {
                init(true, key)
                update(input, 0, input.size)
                generateSignature()
            }
        }
        MpPlatform.init(context, config, signer) { platform, error ->
            when {
                Looper.myLooper() != Looper.getMainLooper() ->
                    pending.resumeWithException(AssertionError("Platform callback missed the main Looper"))
                platform == null -> pending.resumeWithException(AssertionError(error))
                pending.isActive -> pending.resume(platform)
                else -> platform.close()
            }
        }
    }

    /** Starts an actual Dimina app context with the same A claim on both worker calls. */
    private fun startProbe(instrumentation: Instrumentation, host: Activity, dimina: Dimina, caller: String, ticket: String) {
        val metadata = host.assets.open("jsapp/$caller/config.json").bufferedReader().use { JSONObject(it.readText()) }
        val monitor = instrumentation.addMonitor(DiminaActivity::class.java.name, null, false)
        try {
            instrumentation.runOnMainSync {
                dimina.startMiniProgram(host, MiniProgram(
                    appId = caller,
                    name = "BD-03",
                    path = "example/index?claim_app_id=$APP_A&__mpt=$ticket&request_id=$REQUEST_ID",
                    versionCode = metadata.getInt("versionCode"),
                    versionName = metadata.getString("versionName"),
                ))
            }
            val activity = monitor.waitForActivityWithTimeout(10_000) as? DiminaActivity
            assertNotNull("Published Dimina activity opened for $caller", activity)
            instrumentation.runOnMainSync { assertEquals(caller, checkNotNull(activity).getMiniProgram().appId) }
        } finally {
            instrumentation.removeMonitor(monitor)
        }
    }

    /** Reads only the result fields explicitly published by the worker through the native modal. */
    private fun readReceipt(device: UiDevice): JSONObject {
        val node = device.wait(Until.findObject(By.textStartsWith("MP_BD03:")), 20_000)
        assertNotNull("Dimina worker published the BD-03 receipt", node)
        return JSONObject(node.text.removePrefix("MP_BD03:"))
    }

    /** Clears the first worker's modal before the second container is opened. */
    private fun dismissReceipt(device: UiDevice) {
        val button = device.wait(Until.findObject(By.text("继续")), 5_000)
        assertNotNull("Dimina modal confirm button visible", button)
        button.click()
    }

    companion object {
        private const val APP_A = "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ"
        private const val APP_B = "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZY"
        private const val REQUEST_ID = "019b0a00-0000-7000-8000-000000000042"
    }
}
