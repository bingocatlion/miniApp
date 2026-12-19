package co.mp.demo.android

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.os.Looper
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.Until
import co.mp.sdk.dimina.MpPlatform
import com.didi.dimina.Dimina
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeout
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.net.URI
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

/** Time-series acceptance for the real Android handler and its UI delivery. */
@RunWith(AndroidJUnit4::class)
class HostBridgePerfTest {
    /** Verifies serial worker replies, native ingress samples and UI callback thread affinity. */
    @Test
    fun shouldDispatchOneThousandWorkerHandshakesWithinTheBridgeBudget() = runBlocking {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val input = InstrumentationRegistry.getArguments()
        val origin = URI(input.getString("mp_bd03_origin"))
        val appId = checkNotNull(input.getString("mp_launch_app_id"))
        require(origin.scheme == "http" && origin.host == "127.0.0.1" && origin.port in 1..65535)
        val storage = File(context.cacheDir, "br06-${System.nanoTime()}")
        check(storage.mkdir())
        val host = instrumentation.startActivitySync(Intent(context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK))
        val platform = withTimeout(15_000) { initProbePlatform(context, origin, storage) }
        var dimina: Dimina? = null
        try {
            instrumentation.runOnMainSync {
                dimina = Dimina.init(context, Dimina.DiminaConfig.Builder().build()).also(platform::registerExtModules)
            }
            Br06Timing.begin()
            launch(platform, checkNotNull(dimina), host, appId)
            val device = UiDevice.getInstance(instrumentation)
            val result = checkNotNull(device.wait(Until.findObject(By.textStartsWith("MP_BR06:")), 65_000)) {
                "Real Dimina worker did not publish the BR-06 receipt"
            }
            val worker = JSONObject(result.text.removePrefix("MP_BR06:"))
            assertFalse(worker.getBoolean("failed"))
            assertEquals(WARMUP + SAMPLES, worker.getInt("succeeded"))
            val timings = Br06Timing.finish()
            assertEquals("SDK handler samples", WARMUP + SAMPLES, timings.handlers().size)
            assertEquals("UI callback samples", WARMUP + SAMPLES, timings.callbacks().size)
            val handler = summary(timings.handlers().drop(WARMUP))
            val callback = summary(timings.callbacks().drop(WARMUP))
            assertEquals("All delivery callbacks run on Android's main Looper", SAMPLES, callback.getInt("mainLooper"))
            assertTrue("Handler p99 must be under one millisecond", handler.getLong("p99Ns") < 1_000_000)
            assertTrue("UI callback p99 must be under one millisecond", callback.getLong("p99Ns") < 1_000_000)
            val receipt = JSONObject().put("handshakes", worker.getInt("succeeded")).put("warmup", WARMUP)
                .put("handler", handler).put("callback", callback)
            instrumentation.sendStatus(2, Bundle().apply { putString("ANDROID_BR06_RECEIPT", receipt.toString()) })
        } finally {
            Br06Timing.finish()
            instrumentation.runOnMainSync {
                dimina?.closeMiniProgram(appId)
                host.finish()
            }
            platform.close()
        }
    }

    /** Calls the production launch entry and checks the canonical admitted app and main callback. */
    private suspend fun launch(platform: MpPlatform, dimina: Dimina, host: Activity, appId: String) =
        withTimeout(25_000) {
            suspendCancellableCoroutine<Unit> { pending ->
                platform.startMiniProgram(dimina, host, appId, "BR-06", 1007, null, false) { plan, failure ->
                    if (!pending.isActive) return@startMiniProgram
                    if (Looper.myLooper() != Looper.getMainLooper() || failure != null || plan?.appId != appId ||
                        plan.allowed != true) {
                        pending.resumeWithException(AssertionError("BR-06 host launch failed"))
                    } else {
                        pending.resume(Unit)
                    }
                }
            }
        }

    /** Reports nearest-rank elapsed times in nanoseconds and the real calling thread distribution. */
    private fun summary(samples: List<Br06Timing.Sample>): JSONObject {
        val sorted = samples.map { it.elapsedNs() }.sorted()
        assertTrue(sorted.first() > 0)
        return JSONObject().put("samples", samples.size)
            .put("mainLooper", samples.count { it.mainLooper() })
            .put("threadCount", samples.map { it.threadId() }.distinct().size)
            .put("threadNames", JSONArray(samples.map { it.threadName() }.distinct().sorted()))
            .put("p50Ns", sorted[(sorted.size * 50 + 99) / 100 - 1])
            .put("p95Ns", sorted[(sorted.size * 95 + 99) / 100 - 1])
            .put("p99Ns", sorted[(sorted.size * 99 + 99) / 100 - 1])
            .put("maxNs", sorted.last())
    }

    companion object {
        private const val WARMUP = 32
        private const val SAMPLES = 1000
    }
}
