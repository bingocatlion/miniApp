package co.mp.demo.android

import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.Trace
import android.view.Choreographer
import android.view.FrameMetrics
import android.view.Window
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import co.mp.sdk.BindOptions
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.junit.Test
import org.junit.runner.RunWith
import java.net.InetAddress
import java.net.ServerSocket
import kotlin.coroutines.CoroutineContext

/** Measures the signed demo host with the actual bindings on the Android main Looper. */
@RunWith(AndroidJUnit4::class)
class HostSdkPerformanceTest {
    /** Records the first SDK build in this process, then 20 launch binds and SQLite round trips. */
    @Test
    fun shouldMeasureColdStartAndMainThreadStoreCalls(): Unit = runBlocking(Dispatchers.IO) {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val root = kotlin.io.path.createTempDirectory(context.cacheDir.toPath(), "sdk-perf-").toFile()
        val intent = Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val activity = instrumentation.startActivitySync(intent)
        val frames = WindowFrames(activity.window)
        try {
            ServerSocket(0, 1, InetAddress.getByName("127.0.0.1")).use { server ->
                server.soTimeout = 45_000
                instrumentation.sendStatus(2, Bundle().apply {
                    putString("MP_ANDROID_SDK_PERF_PORT", server.localPort.toString())
                })
                server.accept().use { socket ->
                    socket.soTimeout = 45_000
                    val profile = JSONObject(checkNotNull(socket.getInputStream().bufferedReader().readLine()))
                    val appId = profile.getString("app_id")
                    val token = profile.getString("host_user_token")
                    val cold = MainSlices("MpSdk cold build")
                    val buildStart = System.nanoTime()
                    val sdk = withContext(cold) { buildLocalHostSdk(context, profile, root) }
                    val buildNs = System.nanoTime() - buildStart
                    val work = MainSlices("MpSdk bind and Store")
                    try {
                        frames.start()
                        withContext(work) {
                            repeat(20) { index ->
                                val launch = sdk.prepareLaunch(appId)
                                check(launch.allowed)
                                val ticket = requireNotNull(launch.ticket)
                                try {
                                    sdk.bindApp(appId, BindOptions(ticket, token)).use { session ->
                                        session.store().use { store ->
                                            val key = "perf-$index"
                                            val value = byteArrayOf(index.toByte())
                                            store.set(key, value, null)
                                            check(store.get(key)?.contentEquals(value) == true)
                                        }
                                    }
                                } finally {
                                    sdk.closeLaunchTicket(ticket, appId)
                                }
                            }
                        }
                    } finally {
                        frames.stop()
                        sdk.use { it.shutdown() }
                    }
                    val receipt = JSONObject()
                        .put("coldBuildNs", buildNs)
                        .put("coldMainSlices", cold.samples)
                        .put("coldMainMaxNs", cold.maxNs)
                        .put("bindStoreRounds", 20)
                        .put("workMainSlices", work.samples)
                        .put("workMainMaxNs", work.maxNs)
                        .put("frames", frames.samples)
                        .put("frameMaxNs", frames.maxNs)
                        .put("frameMetricDrops", frames.dropped)
                    socket.getOutputStream().bufferedWriter().use {
                        it.appendLine("ANDROID_SDK_PERF_RECEIPT $receipt")
                    }
                }
            }
        } finally {
            instrumentation.runOnMainSync { activity.finish() }
            instrumentation.waitForIdleSync()
            root.deleteRecursively()
        }
    }

    /** Times main-thread SDK segments without counting the intervals between suspend and resume. */
    private class MainSlices(private val label: String) : CoroutineDispatcher() {
        private val main = Handler(Looper.getMainLooper())
        @Volatile var samples = 0
            private set
        @Volatile var maxNs = 0L
            private set

        override fun dispatch(context: CoroutineContext, block: Runnable) {
            check(main.post {
                Trace.beginSection(label)
                val start = System.nanoTime()
                try {
                    block.run()
                } finally {
                    maxNs = maxOf(maxNs, System.nanoTime() - start)
                    samples++
                    Trace.endSection()
                }
            })
        }
    }

    /** Collects whole-window frames for context while redrawing the demo during SDK calls. */
    private class WindowFrames(private val window: Window) : Choreographer.FrameCallback {
        private val worker = HandlerThread("mp-sdk-frame-metrics")
        var samples = 0
            private set
        var maxNs = 0L
            private set
        var dropped = 0
            private set
        private val listener = Window.OnFrameMetricsAvailableListener { _, metrics, lost ->
            samples++
            maxNs = maxOf(maxNs, metrics.getMetric(FrameMetrics.TOTAL_DURATION))
            dropped += lost
        }

        /** Attaches the frame listener and starts drawing on the main Looper. */
        suspend fun start() = withContext(Dispatchers.Main) {
            worker.start()
            window.addOnFrameMetricsAvailableListener(listener, Handler(worker.looper))
            Choreographer.getInstance().postFrameCallback(this@WindowFrames)
        }

        /** Removes the callback and drains metrics before exposing the counters. */
        suspend fun stop() {
            withContext(Dispatchers.Main) {
                Choreographer.getInstance().removeFrameCallback(this@WindowFrames)
                window.removeOnFrameMetricsAvailableListener(listener)
            }
            worker.quitSafely()
            worker.join()
        }

        override fun doFrame(frameTimeNanos: Long) {
            window.decorView.invalidate()
            Choreographer.getInstance().postFrameCallback(this)
        }
    }
}
