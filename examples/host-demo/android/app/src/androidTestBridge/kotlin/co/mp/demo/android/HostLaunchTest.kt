package co.mp.demo.android

import android.app.Activity
import android.app.Instrumentation
import android.content.Intent
import android.net.Uri
import android.os.Looper
import android.system.Os
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.Until
import co.mp.sdk.BindOptions
import co.mp.sdk.BridgeCallException
import co.mp.sdk.EventListener
import co.mp.sdk.AppSession
import co.mp.sdk.ConsentCallback
import co.mp.sdk.ConsentDecision
import co.mp.sdk.ConsentPrompt
import co.mp.sdk.MpWire2Config
import co.mp.sdk.LaunchPlan
import co.mp.sdk.PlatformConsentUi
import co.mp.sdk.SdkException
import co.mp.sdk.dimina.MpPlatform
import com.didi.dimina.Dimina
import com.didi.dimina.ui.container.DiminaActivity
import kotlinx.coroutines.delay
import kotlinx.coroutines.channels.Channel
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
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URI
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

/** Checks admission against the published Dimina container and its downloaded worker. */
@RunWith(AndroidJUnit4::class)
class HostLaunchTest {
    /** Verifies every shared catalog entry against the bound Android SDK and actual worker. */
    @Test
    fun shouldCheckTheCompleteBridgeCatalog() = runBlocking {
        withCatalogTrust { developer -> checkCompleteBridgeCatalog(developer) }
    }

    /** Runs the Android worker and native checks with the same locally approved TLS route. */
    private suspend fun checkCompleteBridgeCatalog(developer: URI) {
        withLaunchFixture(wire2 = true, consent = object : PlatformConsentUi {
            override fun showConsent(prompt: ConsentPrompt, completion: ConsentCallback) {
                check(prompt.appName == "Catalog fixture")
                check(prompt.scopes.map { it.scope } == listOf("openid"))
                completion.use { it.complete(ConsentDecision.Deny) }
            }
        }) {
            val catalog = loadBridgeCatalog()
            val modules = catalog.getJSONArray("modules")
            var oneShots = 0
            val streamModules = mutableListOf<String>()
            for (index in 0 until modules.length()) {
                val module = modules.getJSONObject(index)
                val events = module.getJSONArray("events")
                for (eventIndex in 0 until events.length()) {
                    if (events.getJSONObject(eventIndex).isNull("request")) streamModules.add(module.getString("module"))
                    else oneShots++
                }
            }
            val sdk = platform.sdk()
            val ticket = verifyAdmitted(this, "example/index") {}
            assertBridgeFailure(catalog, "account_not_bound", "MPUpdate", "watch", ticket)
            sdk.bindApp(appId, BindOptions(ticket, "mphu_" + "A".repeat(43))).use { session ->
                assertEquals("mp_usr_01K99YKXYVF3ER0CQ2VP4SH0ZZ", session.userRef())
                assertInvalidStreamTickets(catalog, streamModules)
                assertBridgeFailure(catalog, "unknown_event", "MPUpdate", "unknown", ticket)
                assertAlternateLaunchFailures(catalog)
                val device = UiDevice.getInstance(instrumentation)
                val receipt = requireCatalogReceipt(device)
                assertEquals("MP_CATALOG_READY:$oneShots:${streamModules.size}", receipt.text)
                val button = checkNotNull(device.wait(Until.findObject(By.text("继续")), 5_000))
                button.click()
                assertDeveloperHttps(catalog, ticket, developer)
                assertImDenied(session)
                assertEquals("MP_CATALOG_IM_DENIED", requireCatalogReceipt(device).text)
                checkNotNull(device.wait(Until.findObject(By.text("继续")), 5_000)).click()
                sdk.closeLaunchTicket(ticket, appId)
                assertEquals("MP_CATALOG_END:${streamModules.size}", requireCatalogReceipt(device).text)
                assertImOverflow(catalog)
                instrumentation.sendStatus(2, android.os.Bundle().apply {
                    putString("ANDROID_BRIDGE_CATALOG_RECEIPT", JSONObject()
                        .put("workerOneShots", oneShots).put("workerStreams", streamModules.size)
                        .put("invalidStreamTickets", streamModules.size)
                        .put("developerHttps", true).put("imDenied", true).put("overflowRecoverable", true).toString())
                })
            }
        }
    }

    /** Trusts the disposable test CA only in the current instrumentation process. */
    private suspend fun withCatalogTrust(check: suspend (URI) -> Unit) {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val developer = URI(requireNotNull(InstrumentationRegistry.getArguments().getString("mp_catalog_tls_origin")))
        require(developer.scheme == "https" && developer.host == "localhost" && developer.port in 1..65535)
        val ca = File.createTempFile("catalog-ca-", ".pem", context.cacheDir)
        val previous = Os.getenv("SSL_CERT_FILE")
        try {
            context.assets.open("catalog-ca.pem").use { input -> ca.outputStream().use { input.copyTo(it) } }
            Os.setenv("SSL_CERT_FILE", ca.absolutePath, true)
            check(developer)
        } finally {
            if (previous == null) Os.unsetenv("SSL_CERT_FILE")
            else Os.setenv("SSL_CERT_FILE", previous, true)
            ca.delete()
        }
    }

    /** Compares the successful shared HTTP fixture through the actual authorized Android transport. */
    private suspend fun LaunchFixture.assertDeveloperHttps(catalog: JSONObject, ticket: String, developer: URI) {
        val envelope = JSONObject(catalog.getJSONObject("envelope").toString())
            .put("ticket", ticket).put("appId", appId)
        val request = JSONObject().put("__mp", envelope).put("url", developer.resolve("/status").toASCIIString())
            .put("method", "GET").put("with_token", true)
        val actual = JSONObject(platform.sdk().bridgeInvokeWithDetails(
            "MPRequest", "MPRequest.request", request.toString(), appId,
        ))
        val modules = catalog.getJSONArray("modules")
        val module = (0 until modules.length()).map { modules.getJSONObject(it) }
            .single { it.getString("module") == "MPRequest" }
        val events = module.getJSONArray("events")
        val expected = (0 until events.length()).map { events.getJSONObject(it) }
            .single { it.getString("event") == "request" }.getJSONObject("success")
        assertEquals(expected.keys().asSequence().toSet(), actual.keys().asSequence().toSet())
        assertEquals(expected.getInt("status_code"), actual.getInt("status_code"))
        assertEquals(expected.getJSONObject("headers").getString("content-type"),
            actual.getJSONObject("headers").getString("content-type"))
        assertJsonFields(expected.getJSONObject("data"), actual.getJSONObject("data"))
    }

    /** Confirms the feature gate from a production-shaped Android artifact built without P2P. */
    @Test
    fun shouldRejectCompiledOutCatalogSurface() = runBlocking {
        withLaunchFixture {
            val catalog = loadBridgeCatalog()
            val ticket = verifyAdmitted(this, "example/index", verifyWorker = ::verifyBridgeReceipt)
            assertBridgeFailure(catalog, "surface_disabled", "MPP2P", "discover", ticket)
        }
    }

    /** Reads the shared catalog shipped in the instrumentation APK. */
    private fun LaunchFixture.loadBridgeCatalog(): JSONObject =
        instrumentation.context.assets.open("catalog.json").bufferedReader().use { JSONObject(it.readText()) }

    /** Checks the false-grant and legacy metadata fixtures without altering the live launch. */
    private suspend fun LaunchFixture.assertAlternateLaunchFailures(catalog: JSONObject) {
        val sdk = platform.sdk()
        val restricted = checkNotNull(sdk.prepareLaunch("catalog_restricted").ticket)
        try {
            assertBridgeFailure(catalog, "capability_missing", "MPFile", "upload", restricted)
        } finally {
            sdk.closeLaunchTicket(restricted, appId)
        }
        val legacy = checkNotNull(sdk.prepareLaunch("catalog_legacy").ticket)
        try {
            assertBridgeFailure(catalog, "launch_info_unavailable", "MPUpdate", "getLaunchInfo", legacy)
        } finally {
            sdk.closeLaunchTicket(legacy, appId)
        }
    }

    /** Checks the full expected bridge error for a native-only admission call. */
    private suspend fun LaunchFixture.assertBridgeFailure(
        catalog: JSONObject, fixture: String, module: String, event: String, ticket: String,
    ) {
        val envelope = JSONObject(catalog.getJSONObject("envelope").toString())
            .put("ticket", ticket).put("appId", appId)
        val request = JSONObject().put("__mp", envelope).toString()
        val actual = try {
            platform.sdk().bridgeInvokeWithDetails(module, "$module.$event", request, appId)
            error("$module.$event unexpectedly succeeded")
        } catch (failure: BridgeCallException.Rejected) {
            JSONObject(failure.failureJson)
        }
        val expected = catalogFailure(catalog, fixture)
        val qualified = if (fixture == "unknown_event") "MPBridge.unknown" else "$module.$event"
        val message = expected.getString("errMsg")
        expected.put("errMsg", "$qualified:fail " + message.substringAfter(":fail "))
        assertJsonFields(expected, actual)
    }

    /** The local credential endpoint must reject the genuine Wire2 exchange. */
    private suspend fun assertImDenied(session: AppSession) {
        try {
            session.im().close()
            error("Fixture unexpectedly allowed an IM session")
        } catch (_: SdkException.ApiException) {
            // The exact code is asserted on the resulting bridge packet.
        }
    }

    /** Fills an unattached watch and checks the recovered callback on Android's native binding. */
    private suspend fun LaunchFixture.assertImOverflow(catalog: JSONObject) = withTimeout(30_000) {
        val sdk = platform.sdk()
        val ticket = checkNotNull(sdk.prepareLaunch(appId).ticket)
        val envelope = JSONObject(catalog.getJSONObject("envelope").toString())
            .put("ticket", ticket).put("appId", appId)
        suspend fun call(event: String, sub: String? = null): JSONObject {
            val request = JSONObject().put("__mp", envelope)
            if (sub != null) request.put("sub", sub)
            return JSONObject(sdk.bridgeInvokeWithDetails("MPIM", "MPIM.$event", request.toString(), appId))
        }
        try {
            sdk.bindApp(appId, BindOptions(ticket, "mphu_" + "A".repeat(43))).use { session ->
                val stalled = call("watch").getString("sub")
                repeat(256) { assertImDenied(session) }
                val packets = Channel<JSONObject>(Channel.UNLIMITED)
                sdk.bridgeSubscribeWithDetails("MPIM", ticket, object : EventListener {
                    override fun onEvent(eventJson: String) {
                        check(packets.trySend(JSONObject(eventJson)).isSuccess)
                    }
                }, appId).use {
                    val expected = catalogFailure(catalog, "event_overflow").put("sub", stalled)
                    assertJsonFields(expected, packets.receive())
                    call("unwatch", stalled)
                    val recovered = call("watch").getString("sub")
                    val initial = packets.receive()
                    assertEquals(recovered, initial.getString("sub"))
                    assertEquals(1, initial.getInt("seq"))
                    assertEquals("offline", initial.getJSONObject("payload").getString("state"))
                }
            }
        } finally {
            sdk.closeLaunchTicket(ticket, appId)
        }
    }

    /** Looks up the shared expected packet without changing the source fixture. */
    private fun catalogFailure(catalog: JSONObject, name: String): JSONObject {
        val failures = catalog.getJSONArray("failures")
        return (0 until failures.length()).map { failures.getJSONObject(it) }
            .single { it.getString("name") == name }.getJSONObject("result")
    }

    /** Compares the complete flat field set without depending on object insertion order. */
    private fun assertJsonFields(expected: JSONObject, actual: JSONObject) {
        assertEquals(expected.keys().asSequence().toSet(), actual.keys().asSequence().toSet())
        for (key in expected.keys()) {
            val value = expected.get(key)
            if (value is JSONObject) assertJsonFields(value, actual.getJSONObject(key))
            else assertEquals(key, value, actual.get(key))
        }
    }

    /** Compares the admission failures that cannot be returned via Dimina's event callback. */
    private fun LaunchFixture.assertInvalidStreamTickets(catalog: JSONObject, modules: List<String>) {
        val fixture = catalogFailure(catalog, "ticket_mismatch")
        for (module in modules) {
            val received = try {
                platform.sdk().bridgeSubscribeWithDetails(module, "invalid", object : EventListener {
                    override fun onEvent(eventJson: String) = error("Invalid stream received an event")
                }, appId).close()
                error("Invalid stream was admitted for $module")
            } catch (failure: BridgeCallException.Rejected) {
                JSONObject(failure.failureJson)
            }
            assertEquals(fixture.keys().asSequence().toSet(), received.keys().asSequence().toSet())
            assertEquals("$module.onEvent:fail ticket mismatch", received.getString("errMsg"))
            assertTrue(received.isNull("request_id"))
            for (key in listOf("errCode", "code", "error_key", "retryable")) {
                assertEquals("$module.onEvent $key", fixture.get(key), received.get(key))
            }
            assertEquals(fixture.getJSONObject("details").toString(), received.getJSONObject("details").toString())
        }
    }

    /** Returns the worker's compact receipt, including an exact event name on failure. */
    private fun requireCatalogReceipt(device: UiDevice) = checkNotNull(
        device.wait(Until.findObject(By.textStartsWith("MP_CATALOG_")), 35_000),
    ) { "Real Dimina worker did not emit the Android bridge catalog receipt" }

    /** The published worker gets only its own logical watch events and one terminal packet. */
    @Test
    fun shouldDeliverBridgeEventsToTheAdmittedDiminaWorker() = runBlocking {
        withLaunchFixture {
            val ready: (UiDevice) -> Unit = { device ->
                requirePageReceipt(device, "MP_BR03_READY")
                val button = checkNotNull(device.wait(Until.findObject(By.text("继续")), 5_000))
                button.click()
            }
            val firstTicket = verifyAdmitted(this, "example/index", verifyWorker = ready)
            val secondTicket = verifyAdmitted(this, "example/index", verifyWorker = ready)
            assertTrue("Replacement Activity has its own ticket", firstTicket != secondTicket)
            verifyTicketRetired(platform, appId, firstTicket)
            platform.sdk().closeLaunchTicket(secondTicket, appId)
            requirePageReceipt(UiDevice.getInstance(instrumentation), "MP_BR03_END")
        }
    }

    /** The ticket reaches the worker, keep retains the download, and uninstall removes it. */
    @Test
    fun shouldLaunchWithWorkerTicketAndHonorBothRefusals() = runBlocking {
        withLaunchFixture {
            val container = dimina
            assertFalse("Fixture has no preinstalled canonical package", container.isExistsApp(appId))
            val firstTicket = verifyAdmitted(this, "example/index", verifyWorker = ::verifyBridgeReceipt)
            val ticket = verifyAdmitted(this, "example/index", verifyWorker = ::verifyBridgeReceipt)
            assertTrue("Relaunch gives the replacement worker a fresh ticket", firstTicket != ticket)
            verifyTicketRetired(platform, appId, firstTicket)

            instrumentation.runOnMainSync { assertTrue(container.closeMiniProgram(appId)) }
            verifyTicketRetired(platform, appId, ticket)

            setMode(origin, "refused")
            verifyRefused(this, "keep", null, fromCache = false)
            assertTrue("Keep retains the installed Dimina package", container.isExistsApp(appId))

            setMode(origin, "uninstall")
            verifyRefused(this, "uninstall", true, fromCache = false)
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

    /** The signed production decision keeps its package while offline replays the refusal. */
    @Test
    fun shouldHonorPublishedDelistingOnlineAndOffline() = runBlocking {
        withLaunchFixture {
            val control = requireNotNull(configEndpoint)
            clearPreviousFixturePackage(this)
            assertFalse("Published fixture starts without a local package", dimina.isExistsApp(appId))
            val ticket = verifyAdmitted(this, "pages/index") { device ->
                val node = device.wait(Until.findObject(By.text("已收到宿主启动参数")), 20_000)
                assertNotNull("Released worker rendered its launch ticket receipt", node)
            }
            instrumentation.runOnMainSync { assertTrue(dimina.closeMiniProgram(appId)) }
            verifyTicketRetired(platform, appId, ticket)

            changePublishedFixture(control, "delist")
            verifyRefused(this, "keep", null, fromCache = false)
            assertTrue("The online refusal retains the package", dimina.isExistsApp(appId))

            changePublishedFixture(control, "offline")
            verifyRefused(this, "keep", null, fromCache = true)
            assertTrue("The cached refusal retains the package", dimina.isExistsApp(appId))
        }
    }

    /** Reads actual native acknowledgements rendered by the seeded Android worker. */
    @Test
    fun shouldReportPublishedAndroidLaunch() = runBlocking {
        withLaunchFixture {
            val version = requireNotNull(publishedVersion)
            clearPreviousFixturePackage(this)
            assertFalse("Published fixture starts without a local package", dimina.isExistsApp(appId))
            val ticket = verifyAdmitted(this, "pages/index", bridgeContext = true) { device ->
                requirePageReceipt(device, "已收到宿主启动参数")
                requirePageReceipt(device, "Android 宿主桥已连接")
                requirePageReceipt(device, "已读取发布版本 $version")
                requirePageReceipt(device, "已上报一条启动事件")
            }
            instrumentation.runOnMainSync { assertTrue(dimina.closeMiniProgram(appId)) }
            verifyTicketRetired(platform, appId, ticket)
        }
    }

    /** A UI label appears only after the corresponding released page callback succeeds. */
    private fun requirePageReceipt(device: UiDevice, text: String) {
        assertNotNull("The released worker did not show: $text", device.wait(Until.findObject(By.text(text)), 20_000))
    }

    /** Removes a prior run's disposable installation so the real CDN download is observable again. */
    private suspend fun clearPreviousFixturePackage(fixture: LaunchFixture) = with(fixture) {
        if (!dimina.isExistsApp(appId)) return@with
        withTimeout(10_000) {
            suspendCancellableCoroutine<Unit> { pending ->
                instrumentation.runOnMainSync {
                    dimina.uninstallMiniProgram(appId, clearUserData = false) { result ->
                        if (pending.isActive) pending.resumeWith(result)
                    }
                }
            }
        }
    }

    /** Creates a fresh SDK storage root and opens a native Activity for one probe. */
    private suspend fun withLaunchFixture(
        wire2: Boolean = false,
        consent: PlatformConsentUi? = null,
        verify: suspend LaunchFixture.() -> Unit,
    ) {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val args = InstrumentationRegistry.getArguments()
        val origin = URI(requireNotNull(args.getString("mp_bd03_origin")))
        require(origin.scheme == "http" && origin.host == "127.0.0.1" && origin.port in 1..65535)
        val appId = requireNotNull(args.getString("mp_launch_app_id"))
        val configEndpoint = args.getString("mp_dist_probe_config")?.let(::URI)
        val published = configEndpoint?.let { readPublishedConfiguration(it, origin, appId) }
        val storage = File(context.cacheDir, "launch-${System.nanoTime()}")
        check(storage.mkdir())
        val host = instrumentation.startActivitySync(
            Intent(context, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK),
        )
        val platform = withTimeout(15_000) {
            if (published == null) {
                val im = if (wire2) MpWire2Config("mp_fixture", ByteArray(32) { 24 }) else null
                initProbePlatform(context, origin, storage, im = im, consent = consent)
            } else {
                initProbePlatform(context, origin, storage, published.getString("hostKey"), published.getString("hostSecret"))
            }
        }
        var dimina: Dimina? = null
        try {
            instrumentation.runOnMainSync {
                dimina = Dimina.init(context, Dimina.DiminaConfig.Builder().build()).also(platform::registerExtModules)
            }
            LaunchFixture(
                instrumentation, platform, checkNotNull(dimina), host, origin, appId,
                published?.getString("appAlias") ?: "demo_app", configEndpoint, published?.getLong("versionCode"),
            ).verify()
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
        val selector: String,
        val configEndpoint: URI?,
        val publishedVersion: Long?,
    )

    /** Checks the runtime path and manifest, then waits for the worker's rendered receipt. */
    private suspend fun verifyAdmitted(
        fixture: LaunchFixture,
        entry: String,
        bridgeContext: Boolean = false,
        verifyWorker: (UiDevice) -> Unit,
    ): String = with(fixture) {
        val monitor = instrumentation.addMonitor(DiminaActivity::class.java.name, null, false)
        try {
            val (prepared, failure) = launch(platform, dimina, host, selector, bridgeContext)
            assertNull(failure?.reason, failure)
            val plan = checkNotNull(prepared)
            assertTrue(plan.allowed)
            assertEquals(appId, plan.appId)
            assertEquals(entry, plan.entryPath)
            if (publishedVersion != null) {
                assertEquals(publishedVersion, plan.versionCode)
                assertFalse(plan.fromCache)
            }
            val ticket = requireNotNull(plan.ticket)
            val activity = monitor.waitForActivityWithTimeout(10_000) as? DiminaActivity
            assertNotNull("Published container resumed", activity)
            instrumentation.runOnMainSync {
                val program = checkNotNull(activity).getMiniProgram()
                assertEquals(appId, program.appId)
                val context = if (bridgeContext) "&__mpa=$appId&__mpTransport=dimina-android" else ""
                assertTrue("Expected the admitted Android launch query",
                    program.path == "$entry?__mpt=$ticket$context")
                if (bridgeContext) assertEquals(1001, program.scene)
                assertTrue("Dimina receives the manifest URL verbatim",
                    program.updateManifestUrl == plan.manifestUrl)
                assertEquals(setOf("mt", "lang"), Uri.parse(program.updateManifestUrl).queryParameterNames)
            }
            verifyWorker(UiDevice.getInstance(instrumentation))
            assertTrue("Dimina downloaded and installed the fixture", dimina.isExistsApp(appId))
            ticket
        } finally {
            instrumentation.removeMonitor(monitor)
        }
    }

    /** The mock worker performs a signed bridge handshake using its launch query. */
    private fun verifyBridgeReceipt(device: UiDevice) {
        val node = device.wait(Until.findObject(By.textStartsWith("MP_LAUNCH:")), 20_000)
        assertNotNull("Real worker published the BR-08 receipt", node)
        val receipt = JSONObject(node.text.removePrefix("MP_LAUNCH:"))
        assertEquals("success", receipt.getString("callback"))
        assertEquals(1, receipt.getInt("version"))
        assertEquals(1, receipt.getJSONArray("keys").length())
        assertEquals("__mpt", receipt.getJSONArray("keys").getString(0))
    }

    /** Checks 9018 and the action without opening a new container for a refused request. */
    private suspend fun verifyRefused(
        fixture: LaunchFixture,
        action: String,
        removed: Boolean?,
        fromCache: Boolean,
    ) = with(fixture) {
        val monitor = instrumentation.addMonitor(DiminaActivity::class.java.name, null, false)
        try {
            val (plan, failure) = launch(platform, dimina, host, selector)
            assertNotNull("Expected a refusal plan, callback code ${failure?.code}", plan)
            assertFalse(checkNotNull(plan).allowed)
            assertEquals(fromCache, plan.fromCache)
            assertNull(plan.ticket)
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

    /** Loads only the supplied loopback relay's one-time seeded host configuration. */
    private fun readPublishedConfiguration(endpoint: URI, origin: URI, appId: String): JSONObject {
        require(endpoint.scheme == origin.scheme && endpoint.authority == origin.authority)
        val connection = endpoint.toURL().openConnection() as HttpURLConnection
        try {
            connection.connectTimeout = 5_000
            connection.readTimeout = 5_000
            val config = connection.inputStream.bufferedReader().use { JSONObject(it.readText()) }
            assertEquals(origin.toASCIIString(), config.getString("origin"))
            assertEquals(appId, config.getString("appId"))
            return config
        } catch (_: IOException) {
            throw AssertionError("The local published fixture configuration was unavailable")
        } finally {
            connection.disconnect()
        }
    }

    /** Changes the disposable fixture listing or disconnects its distribution transport. */
    private fun changePublishedFixture(endpoint: URI, transition: String) {
        val connection = endpoint.resolve(endpoint.path + "/" + transition).toURL().openConnection() as HttpURLConnection
        try {
            connection.connectTimeout = 5_000
            connection.readTimeout = 20_000
            connection.requestMethod = "POST"
            assertEquals(200, connection.responseCode)
        } catch (_: IOException) {
            throw AssertionError("The local published fixture could not change state")
        } finally {
            connection.disconnect()
        }
    }

    /** Calls the public SDK on the host and records completion on the main Looper. */
    private suspend fun launch(
        platform: MpPlatform,
        container: Dimina,
        host: Activity,
        selector: String,
        bridgeContext: Boolean = false,
    ): Pair<LaunchPlan?, MpPlatform.LaunchFailure?> = withTimeout(25_000) {
        suspendCancellableCoroutine { pending ->
            val callback = MpPlatform.LaunchCallback { plan, failure ->
                if (Looper.myLooper() != Looper.getMainLooper()) {
                    pending.resumeWithException(AssertionError("Launch callback missed the main Looper"))
                } else if (pending.isActive) {
                    pending.resume(plan to failure)
                }
            }
            if (bridgeContext) {
                platform.startMiniProgramWithBridgeContext(container, host, selector, "启动探针", 1001, null, true, callback)
            } else {
                platform.startMiniProgram(container, host, selector, "启动探针", 1007, null, true, callback)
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
