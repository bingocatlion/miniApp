package co.mp.demo.android

import android.app.Activity
import android.app.Instrumentation
import android.content.Intent
import android.net.Uri
import android.os.Looper
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.Until
import co.mp.sdk.LaunchPlan
import co.mp.sdk.SdkException
import co.mp.sdk.dimina.MpPlatform
import com.didi.dimina.Dimina
import com.didi.dimina.ui.container.DiminaActivity
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeout
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.net.HttpURLConnection
import java.net.URI
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

/** Checks admission against the published Dimina container and its downloaded worker. */
@RunWith(AndroidJUnit4::class)
class HostLaunchTest {
    /** The ticket reaches the worker, keep retains the download, and uninstall removes it. */
    @Test
    fun shouldLaunchWithWorkerTicketAndHonorBothRefusals() = runBlocking {
        withLaunchFixture {
            val container = dimina
            assertFalse("Fixture has no preinstalled canonical package", container.isExistsApp(appId))
            val firstTicket = verifyAdmitted(instrumentation, platform, container, host, appId)
            val ticket = verifyAdmitted(instrumentation, platform, container, host, appId)
            assertTrue("Relaunch gives the replacement worker a fresh ticket", firstTicket != ticket)
            verifyTicketRetired(platform, appId, firstTicket)

            instrumentation.runOnMainSync { assertTrue(container.closeMiniProgram(appId)) }
            verifyTicketRetired(platform, appId, ticket)

            setMode(origin, "refused")
            verifyRefused(instrumentation, platform, container, host, "keep", null)
            assertTrue("Keep retains the installed Dimina package", container.isExistsApp(appId))

            setMode(origin, "uninstall")
            verifyRefused(instrumentation, platform, container, host, "uninstall", true)
            assertFalse("Uninstall removes the installed Dimina package", container.isExistsApp(appId))
        }
    }

    /** A cold offline attempt reports 9001 through the real Android native SDK and opens no view. */
    @Test
    fun shouldRejectOfflineLaunchWithoutCachedDecision() = runBlocking {
        withLaunchFixture {
            assertFalse("Offline fixture starts without a local package", dimina.isExistsApp(appId))
            setMode(origin, "offline")
            val monitor = instrumentation.addMonitor(DiminaActivity::class.java.name, null, false)
            try {
                val (plan, failure) = launch(platform, dimina, host, appId)
                assertNull("No launch plan exists without a usable offline decision", plan)
                val result = checkNotNull(failure)
                assertEquals(9001, result.code)
                assertEquals("launch_offline_no_cache", result.reason)
                assertNull(result.action)
                assertNull(result.packageRemoved)
                assertNull("An offline denial cannot open Dimina", monitor.waitForActivityWithTimeout(700))
                assertEquals(0, monitor.hits)
                assertFalse("An offline denial cannot install the package", dimina.isExistsApp(appId))
            } finally {
                instrumentation.removeMonitor(monitor)
            }
        }
    }

    /** Creates a fresh SDK storage root and opens a native Activity for one probe. */
    private suspend fun withLaunchFixture(verify: suspend LaunchFixture.() -> Unit) {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val args = InstrumentationRegistry.getArguments()
        val origin = URI(requireNotNull(args.getString("mp_bd03_origin")))
        require(origin.scheme == "http" && origin.host == "127.0.0.1" && origin.port in 1..65535)
        val appId = requireNotNull(args.getString("mp_launch_app_id"))
        val storage = File(context.cacheDir, "launch-${System.nanoTime()}")
        check(storage.mkdir())
        val host = instrumentation.startActivitySync(
            Intent(context, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK),
        )
        val platform = withTimeout(15_000) { initProbePlatform(context, origin, storage) }
        var dimina: Dimina? = null
        try {
            instrumentation.runOnMainSync {
                dimina = Dimina.init(context, Dimina.DiminaConfig.Builder().build()).also(platform::registerExtModules)
            }
            LaunchFixture(instrumentation, platform, checkNotNull(dimina), host, origin, appId).verify()
        } finally {
            instrumentation.runOnMainSync {
                dimina?.closeMiniProgram(appId)
                host.finish()
            }
            platform.close()
        }
    }

    /** Holds one test's independent native runtime and loopback endpoint. */
    private data class LaunchFixture(
        val instrumentation: Instrumentation,
        val platform: MpPlatform,
        val dimina: Dimina,
        val host: Activity,
        val origin: URI,
        val appId: String,
    )

    /** Checks the runtime path, manifest query and actual JavaScript bridge receipt. */
    private suspend fun verifyAdmitted(
        instrumentation: Instrumentation,
        platform: MpPlatform,
        container: Dimina,
        host: Activity,
        appId: String,
    ): String {
        val monitor = instrumentation.addMonitor(DiminaActivity::class.java.name, null, false)
        try {
            val (prepared, failure) = launch(platform, container, host, "demo_app")
            assertNull(failure?.reason, failure)
            val plan = checkNotNull(prepared)
            assertTrue(plan.allowed)
            assertEquals(appId, plan.appId)
            val ticket = requireNotNull(plan.ticket)
            val activity = monitor.waitForActivityWithTimeout(10_000) as? DiminaActivity
            assertNotNull("Published container resumed", activity)
            instrumentation.runOnMainSync {
                val program = checkNotNull(activity).getMiniProgram()
                assertEquals(appId, program.appId)
                assertTrue("Issued ticket is the only launch query parameter",
                    program.path == "example/index?__mpt=$ticket")
                assertTrue("Dimina receives the manifest URL verbatim",
                    program.updateManifestUrl == plan.manifestUrl)
                assertEquals(setOf("mt", "lang"), Uri.parse(program.updateManifestUrl).queryParameterNames)
            }
            val node = UiDevice.getInstance(instrumentation)
                .wait(Until.findObject(By.textStartsWith("MP_LAUNCH:")), 20_000)
            assertNotNull("Real worker published the BR-08 receipt", node)
            val receipt = JSONObject(node.text.removePrefix("MP_LAUNCH:"))
            assertEquals("success", receipt.getString("callback"))
            assertEquals(1, receipt.getInt("version"))
            assertEquals(1, receipt.getJSONArray("keys").length())
            assertEquals("__mpt", receipt.getJSONArray("keys").getString(0))
            assertTrue("Dimina downloaded and installed the fixture", container.isExistsApp(appId))
            return ticket
        } finally {
            instrumentation.removeMonitor(monitor)
        }
    }

    /** Checks 9018 and the action without opening a new container for a refused request. */
    private suspend fun verifyRefused(
        instrumentation: Instrumentation,
        platform: MpPlatform,
        container: Dimina,
        host: Activity,
        action: String,
        removed: Boolean?,
    ) {
        val monitor = instrumentation.addMonitor(DiminaActivity::class.java.name, null, false)
        try {
            val (plan, failure) = launch(platform, container, host, "demo_app")
            assertFalse(checkNotNull(plan).allowed)
            val result = checkNotNull(failure)
            assertEquals(9018, result.code)
            assertEquals("delisted", result.reason)
            assertEquals(action, result.action)
            assertEquals(removed, result.packageRemoved)
            assertNull("A refused launch cannot open Dimina", monitor.waitForActivityWithTimeout(700))
        } finally {
            instrumentation.removeMonitor(monitor)
        }
    }

    /** Calls the public SDK on the host and records completion on the main Looper. */
    private suspend fun launch(
        platform: MpPlatform,
        container: Dimina,
        host: Activity,
        selector: String,
    ): Pair<LaunchPlan?, MpPlatform.LaunchFailure?> = withTimeout(25_000) {
        suspendCancellableCoroutine { pending ->
            platform.startMiniProgram(container, host, selector, "启动探针", 1007, null, true) { plan, failure ->
                if (Looper.myLooper() != Looper.getMainLooper()) {
                    pending.resumeWithException(AssertionError("Launch callback missed the main Looper"))
                } else if (pending.isActive) {
                    pending.resume(plan to failure)
                }
            }
        }
    }

    /** Waits for the real Activity teardown to invalidate the SDK ticket. */
    private suspend fun verifyTicketRetired(platform: MpPlatform, appId: String, ticket: String) {
        withTimeout(10_000) {
            while (isTicketActive(platform, appId, ticket)) delay(50)
        }
    }

    /** Reads the exact ticket's status from the native SDK without logging the credential. */
    private fun isTicketActive(platform: MpPlatform, appId: String, ticket: String): Boolean = try {
        platform.sdk().verifyLaunchTicket(ticket, appId)
        true
    } catch (_: SdkException) {
        false
    }

    /** Switches only this test process's loopback distribution scenario. */
    private fun setMode(origin: URI, mode: String) {
        val connection = origin.resolve("/__demo/state").toURL().openConnection() as HttpURLConnection
        try {
            connection.connectTimeout = 5_000
            connection.readTimeout = 5_000
            connection.requestMethod = "POST"
            connection.setRequestProperty("Content-Type", "application/json")
            connection.doOutput = true
            connection.outputStream.use { it.write(JSONObject().put("mode", mode).toString().toByteArray()) }
            assertEquals(200, connection.responseCode)
        } finally {
            connection.disconnect()
        }
    }
}
