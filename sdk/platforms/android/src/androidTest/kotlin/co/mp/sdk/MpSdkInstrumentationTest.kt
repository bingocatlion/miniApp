package co.mp.sdk

import android.content.Context
import android.media.MediaExtractor
import android.media.MediaFormat
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import co.mp.sdk.media.nativecompressor.AndroidVideoExport
import co.mp.sdk.media.nativecompressor.MpNativeVideoCompressor
import co.mp.sdk.media.nativecompressor.MpAndroidPlatformMediaProcessor
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.util.concurrent.CancellationException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

@RunWith(AndroidJUnit4::class)
class MpSdkInstrumentationTest {
    private lateinit var context: Context
    private lateinit var tempDir: File

    @Before
    fun setUp() {
        context = ApplicationProvider.getApplicationContext()
        tempDir = File(context.cacheDir, "mp_instrumentation_test_${System.currentTimeMillis()}")
        tempDir.mkdirs()
    }

    @After
    fun tearDown() {
        tempDir.deleteRecursively()
    }

    @Test
    fun testSDKInitializationWithAndroidContext() = runBlocking {
        val storageRoot = File(tempDir, "platform-sdk")
        val config = MpConfig(
            hostKey = "hk_" + "A".repeat(24),
            hostSecret = "A".repeat(43),
            baseUrl = "http://127.0.0.1:1",
            authIssuer = null,
            storageRoot = storageRoot.absolutePath,
            deviceId = "android-instrumentation-test",
            platform = "android",
            devicePublicKey = ByteArray(32) { 2 },
            virtualFilePrefix = null,
            im = null,
        )
        val signer = object : PlatformDeviceSigner {
            override fun signDevice(input: ByteArray): ByteArray = error("Foundation must not sign network requests")
        }
        val sdk = MpSdkBuilder(config, signer).build()
        try {
            val readiness = JSONObject(sdk.readinessJson())
            assertEquals("ready", readiness.getString("foundation"))
            assertEquals("unbound", readiness.getString("account"))
            assertTrue(!storageRoot.exists())
        } finally {
            sdk.shutdown()
        }
    }

    @Test
    fun testFileManagerUsesCurrentGeneratedFactory() = runBlocking {
        val fileManager = FileManager.openLocal(File(tempDir, "local-media").absolutePath)
        try {
            assertEquals(0UL, fileManager.getCacheSize())
            assertNotNull(fileManager.getStorageStats())
            assertTrue(context.cacheDir.exists())
            assertTrue(context.cacheDir.canWrite())
        } finally {
            fileManager.close()
        }
    }

    @Test
    fun testMessagingClientUsesCurrentGeneratedConstructors() = runBlocking {
        val messagingClient = MessagingClient.forWire2("ws://127.0.0.1:1/ws/integrated", null, null)

        assertNotNull(messagingClient)
        assertEquals(ConnectionState.DISCONNECTED, messagingClient.getConnectionState())
    }

    @Test
    fun testNativeVideoCompressorCompressesDemoVideoWhenFixtureExists() {
        val input = findNativeVideoDemoFixture()
        assumeTrue(
            "Native video compressor fixture not found. Push demos_video.mov to /sdcard/Download/demos_video.mov or package it as instrumentation asset.",
            input?.isFile == true,
        )
        val output = File(tempDir, "mp-native-compressed.mp4")
        output.delete()
        val requestJson =
            JSONObject()
                .put("input", JSONObject().put("kind", "local_file").put("local_path", input!!.absolutePath))
                .put("output", JSONObject().put("kind", "local_file").put("local_path", output.absolutePath))
                .put(
                    "options",
                    JSONObject()
                        .put("quality", "medium")
                        .put("disable_audio", false)
                        .put("output_container", "mp4"),
                )
                .toString()
        val latch = CountDownLatch(1)
        var resultJson = ""

        MpNativeVideoCompressor(context).startCompressionJson(
            requestJson = requestJson,
            onProgress = {},
            completion = {
                resultJson = it
                latch.countDown()
            },
        )

        assertTrue("Native video compression should complete within 120 seconds", latch.await(120, TimeUnit.SECONDS))
        val result = JSONObject(resultJson)
        assertEquals("native-light-compressor", result.getString("engine"))
        assertEquals("completed", result.getString("status"))
        assertTrue("Native video compression output should exist", output.isFile)
        assertTrue("Native video compression output should be non-empty", output.length() > 0L)
    }

    /** Inspects a real HEVC input and the AVC/AAC output produced by the Android processor. */
    @Test
    fun testTranscodeHevcInputToAvcKeepsAac() {
        val input = checkNotNull(copyInstrumentationAssetToCache("mp-transcode-hevc-aac.mp4"))
        val output = File(tempDir, "mp-transcode-avc-aac.mp4")
        val cover = File(tempDir, "unused-cover.jpg")
        val options = JSONObject().put("container", "mp4").put("video_codec", "h264")
            .put("audio_codec", "aac").put("keep_original_when_smaller", false)
        val request = JSONObject().put("operation", "transcode").put("task_id", "android-encoder-test")
            .put("input_local_path", input.absolutePath).put("output_video_path", output.absolutePath)
            .put("output_cover_path", cover.absolutePath).put("transcode_options", options)
        val processor = MpAndroidPlatformMediaProcessor(context)
        assertEquals(setOf(MediaFormat.MIMETYPE_VIDEO_HEVC, MediaFormat.MIMETYPE_AUDIO_AAC), trackFormats(input))
        val result = JSONObject(processor.processVideoUploadJson(request.toString()))
        assertEquals(setOf(MediaFormat.MIMETYPE_VIDEO_AVC, MediaFormat.MIMETYPE_AUDIO_AAC), trackFormats(output))
        val streams = JSONObject(result.getString("video_result_json"))
        assertEquals("h264", streams.getString("video_codec"))
        assertEquals("aac", streams.getString("audio_codec"))
        assertTrue("Transcode should not allocate a cover image", !cover.exists())

        options.put("video_codec", "vp9")
        try {
            processor.processVideoUploadJson(request.toString())
            throw AssertionError("Unsupported encoder produced a success response")
        } catch (failure: SdkException.FileOperationException) {
            assertEquals(9016, failure.failure.code)
        }
    }

    /** Requires real HEVC video and AAC audio from a source that contains neither codec. */
    @Test
    fun testTranscodeAvcAndAmrToHevcAndAac() {
        val input = checkNotNull(copyInstrumentationAssetToCache("mp-transcode-h264-amr.mp4"))
        val output = File(tempDir, "mp-transcode-hevc-aac.mp4")
        val cover = File(tempDir, "unused-cover.jpg")
        assertEquals(setOf(MediaFormat.MIMETYPE_VIDEO_AVC, MediaFormat.MIMETYPE_AUDIO_AMR_NB), trackFormats(input))

        val options = JSONObject().put("container", "mp4").put("video_codec", "hevc")
            .put("audio_codec", "aac").put("keep_original_when_smaller", false)
        val request = JSONObject().put("operation", "transcode").put("task_id", "android-hevc-encoder-test")
            .put("input_local_path", input.absolutePath).put("output_video_path", output.absolutePath)
            .put("output_cover_path", cover.absolutePath).put("transcode_options", options)
        val result = JSONObject(MpAndroidPlatformMediaProcessor(context).processVideoUploadJson(request.toString()))
        assertEquals(setOf(MediaFormat.MIMETYPE_VIDEO_HEVC, MediaFormat.MIMETYPE_AUDIO_AAC), trackFormats(output))
        val streams = JSONObject(result.getString("video_result_json"))
        assertEquals("hevc", streams.getString("video_codec"))
        assertEquals("aac", streams.getString("audio_codec"))
        assertTrue(!cover.exists())

        val sameCodecOutput = File(tempDir, "mp-reencoded-avc-aac.mp4")
        options.put("video_codec", "h264")
        request.put("output_video_path", sameCodecOutput.absolutePath)
        MpAndroidPlatformMediaProcessor(context).processVideoUploadJson(request.toString())
        assertEquals(setOf(MediaFormat.MIMETYPE_VIDEO_AVC, MediaFormat.MIMETYPE_AUDIO_AAC), trackFormats(sameCodecOutput))
    }

    /** A cancelled queued export never starts its encoder or creates an output file. */
    @Test
    fun testCancelledVideoExportDoesNotCreateOutput() {
        val input = checkNotNull(copyInstrumentationAssetToCache("mp-transcode-h264-amr.mp4"))
        val output = File(tempDir, "mp-cancelled-export.mp4")
        AndroidVideoExport(context).use { export ->
            export.cancel()
            try {
                export.transcode(input, output, MediaFormat.MIMETYPE_VIDEO_AVC, true, 5)
                throw AssertionError("Cancelled export returned success")
            } catch (expected: CancellationException) {
                assertEquals("Android video transcode cancelled", expected.message)
            }
        }
        assertTrue(!output.exists())
    }

    /** Reads stream MIME types directly from an input or output file. */
    private fun trackFormats(file: File): Set<String> {
        val extractor = MediaExtractor()
        try {
            extractor.setDataSource(file.absolutePath)
            return (0 until extractor.trackCount).mapNotNull {
                extractor.getTrackFormat(it).getString(MediaFormat.KEY_MIME)
            }.toSet()
        } finally {
            extractor.release()
        }
    }

    @Test
    fun testProgressCallbacksOnAndroid() {
        val latch = CountDownLatch(3)
        var progressUpdates = 0
        var lastProgress = 0

        val progressListener =
            object : TestProgressListener() {
                override fun onProgress(
                    current: ULong,
                    total: ULong,
                ) {
                    progressUpdates++
                    if (total > 0UL) {
                        lastProgress = ((current.toDouble() / total.toDouble()) * 100).toInt()
                    }
                    latch.countDown()
                }
            }

        runOnUiThread {
            progressListener.onProgress(0UL, 100UL)
            progressListener.onProgress(50UL, 100UL)
            progressListener.onProgress(100UL, 100UL)
        }

        assertTrue(latch.await(5, TimeUnit.SECONDS))
        assertEquals(3, progressUpdates)
        assertEquals(100, lastProgress)
    }

    @Test
    fun testMessageCallbacksOnAndroid() {
        val latch = CountDownLatch(2)
        val receivedMessages = mutableListOf<Message>()

        val messageListener =
            object : TestMessageListener() {
                override fun onMessage(message: Message) {
                    receivedMessages.add(message)
                    latch.countDown()
                }
            }

        val message1 = testMessage(1L, 2L, 1L, "First Android test message")
        val message2 = testMessage(2L, 3L, 1L, "Second Android test message")

        runOnUiThread {
            messageListener.onMessage(message1)
            messageListener.onMessage(message2)
        }

        assertTrue(latch.await(5, TimeUnit.SECONDS))
        assertEquals(listOf(message1.content, message2.content), receivedMessages.map { it.content })
    }

    private fun findNativeVideoDemoFixture(): File? {
        val assetCopy = copyInstrumentationAssetToCache("demos_video.mov")
        if (assetCopy?.isFile == true) {
            return assetCopy
        }
        val externalCandidates =
            listOf(
                File("/sdcard/Download/demos_video.mov"),
                File("/sdcard/Movies/demos_video.mov"),
            )
        return externalCandidates.firstOrNull { it.isFile }
    }

    private fun copyInstrumentationAssetToCache(assetName: String): File? =
        try {
            val output = File(tempDir, assetName)
            InstrumentationRegistry.getInstrumentation().context.assets.open(assetName).use { input ->
                output.outputStream().use { stream ->
                    input.copyTo(stream)
                }
            }
            output
        } catch (_: Throwable) {
            null
        }

    private fun runOnUiThread(action: () -> Unit) {
        InstrumentationRegistry.getInstrumentation().runOnMainSync(action)
    }
}
