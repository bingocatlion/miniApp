package co.mp.sdk

import android.content.Context
import android.os.Handler
import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

@RunWith(AndroidJUnit4::class)
class CallbackInstrumentationTest {
    private lateinit var context: Context
    private lateinit var tempDir: File
    private lateinit var mainHandler: Handler

    @Before
    fun setUp() {
        context = ApplicationProvider.getApplicationContext()
        tempDir = File(context.cacheDir, "callback_instrumentation_test_${System.currentTimeMillis()}")
        tempDir.mkdirs()
        mainHandler = Handler(Looper.getMainLooper())
    }

    @After
    fun tearDown() {
        tempDir.deleteRecursively()
    }

    @Test
    fun testProgressCallbacksOnMainThread() {
        val latch = CountDownLatch(5)
        val isMainThread = mutableListOf<Boolean>()

        val progressListener =
            object : TestProgressListener() {
                override fun onProgress(
                    current: ULong,
                    total: ULong,
                ) {
                    isMainThread.add(Looper.myLooper() == Looper.getMainLooper())
                    latch.countDown()
                }
            }

        mainHandler.post {
            listOf(0UL, 25UL, 50UL, 75UL, 100UL).forEach {
                progressListener.onProgress(it, 100UL)
            }
        }

        assertTrue(latch.await(5, TimeUnit.SECONDS))
        assertEquals(5, isMainThread.size)
        isMainThread.forEach { assertTrue(it) }
    }

    @Test
    fun testMessageCallbacksAcceptCurrentGeneratedMessageModel() {
        val latch = CountDownLatch(3)
        val receivedMessages = mutableListOf<Message>()

        val messageListener =
            object : TestMessageListener() {
                override fun onMessage(message: Message) {
                    receivedMessages.add(message)
                    latch.countDown()
                }
            }

        val messages =
            listOf(
                testMessage(1L, 2L, 1L, "First message"),
                testMessage(2L, 3L, 1L, "Second message"),
                testMessage(3L, 4L, 1L, "Third message"),
            )

        mainHandler.post {
            messages.forEach { messageListener.onMessage(it) }
        }

        assertTrue(latch.await(5, TimeUnit.SECONDS))
        assertEquals(listOf("First message", "Second message", "Third message"), receivedMessages.map { it.content })
    }

    @Test
    fun testConnectionStateCallbacksUseCurrentEnumValues() {
        val latch = CountDownLatch(4)
        val stateChanges = mutableListOf<ConnectionState>()

        val stateListener =
            object : TestConnectionStateListener() {
                override fun onStateChange(state: ConnectionState) {
                    stateChanges.add(state)
                    latch.countDown()
                }
            }

        val states =
            listOf(
                ConnectionState.CONNECTING,
                ConnectionState.CONNECTED,
                ConnectionState.RECONNECTING,
                ConnectionState.DISCONNECTED,
            )

        mainHandler.post {
            states.forEach { stateListener.onStateChange(it) }
        }

        assertTrue(latch.await(5, TimeUnit.SECONDS))
        assertEquals(states, stateChanges)
    }

    @Test
    fun testCallbacksFromBackgroundThreads() {
        val latch = CountDownLatch(10)
        val callbackCount = AtomicInteger(0)

        val progressListener =
            object : TestProgressListener() {
                override fun onProgress(
                    current: ULong,
                    total: ULong,
                ) {
                    callbackCount.incrementAndGet()
                    latch.countDown()
                }
            }

        repeat(10) { i ->
            Thread {
                progressListener.onProgress(i.toULong(), 10UL)
            }.start()
        }

        assertTrue(latch.await(10, TimeUnit.SECONDS))
        assertEquals(10, callbackCount.get())
    }
}
