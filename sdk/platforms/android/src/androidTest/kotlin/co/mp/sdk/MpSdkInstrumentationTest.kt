package co.mp.sdk

import android.content.Context
import android.media.MediaExtractor
import android.media.MediaFormat
import android.media.MediaMetadataRetriever
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import co.mp.sdk.media.nativecomposition.MpAndroidPlatformMediaCompositionProcessor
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
import java.util.concurrent.TimeoutException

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

    /** Reads the trimmed AVC/AAC result and compares pixels against the requested source time. */
    @Test
    fun testComposesTrimmedVideoIntoAnExactCanvas() {
        val input = checkNotNull(copyInstrumentationAssetToCache("mp-transcode-hevc-aac.mp4"))
        val output = File(tempDir, "composed.mp4")
        val result = JSONObject(MpAndroidPlatformMediaCompositionProcessor(context).composeMediaJson(
            compositionRequest(input, output),
        ))
        assertEquals(output.absolutePath, result.getString("output_local_path"))
        assertEquals(setOf(MediaFormat.MIMETYPE_VIDEO_AVC, MediaFormat.MIMETYPE_AUDIO_AAC), trackFormats(output))
        val video = mediaFormats(output).single { it.getString(MediaFormat.KEY_MIME) == MediaFormat.MIMETYPE_VIDEO_AVC }
        assertEquals(320, video.getInteger(MediaFormat.KEY_WIDTH))
        assertEquals(240, video.getInteger(MediaFormat.KEY_HEIGHT))
        val duration = video.getLong(MediaFormat.KEY_DURATION)
        assertTrue("Expected a 250 ms clip, found ${duration} us", duration in 215_000L..285_000L)

        val early = frameBrightness(input, 80_000, 0.5f)
        val expected = frameBrightness(input, 280_000, 0.5f)
        val actual = frameBrightness(output, 80_000, 0.5f)
        assertTrue("Fixture must distinguish the selected source interval", expected - early > 30)
        assertTrue("Expected source brightness $expected, found $actual", kotlin.math.abs(actual - expected) <= 24)
        assertTrue("Expected black letterbox", frameBrightness(output, 80_000, 0.03f) < 20)
    }

    /** Keeps the tail pictures of a clipped HEVC GOP even when their reference arrives first. */
    @Test
    fun testShortCompositionKeepsReorderedTailPictures() {
        val input = checkNotNull(copyInstrumentationAssetToCache("mp-transcode-hevc-aac.mp4"))
        val output = File(tempDir, "reordered-tail.mp4")
        MpAndroidPlatformMediaCompositionProcessor(context).composeMediaJson(compositionRequest(input, output))

        assertEquals(setOf(MediaFormat.MIMETYPE_VIDEO_AVC, MediaFormat.MIMETYPE_AUDIO_AAC), trackFormats(output))
        val times = videoSampleTimes(output)
        assertEquals("Expected every source picture in the 250 ms window", 8, times.size)
        assertTrue("Expected the picture at 200 ms, found $times", times.any { it in 199_000L..201_000L })
        assertTrue("Expected the last clipped source picture at 233 ms, found $times", times.last() in 232_000L..234_000L)
        val expected = frameBrightness(input, 433_000, 0.5f)
        val actual = frameBrightness(output, 233_000, 0.5f)
        assertTrue("Expected source tail brightness $expected, found $actual", kotlin.math.abs(expected - actual) <= 12)
    }

    /** Verifies exact lower and higher output rates, including an overlay on one generated frame. */
    @Test
    fun testCompositionResamplesFramesAndRendersOverlaysOnOutputClock() {
        val input = checkNotNull(copyInstrumentationAssetToCache("mp-transcode-hevc-aac.mp4"))
        val overlayFile = File(tempDir, "fps-marker.png")
        val marker = android.graphics.Bitmap.createBitmap(16, 16, android.graphics.Bitmap.Config.ARGB_8888)
        try {
            marker.eraseColor(android.graphics.Color.RED)
            overlayFile.outputStream().use { check(marker.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, it)) }
        } finally {
            marker.recycle()
        }
        val overlay = JSONObject().put("id", "marker").put("kind", "image")
            .put("source", JSONObject().put("local_path", overlayFile.absolutePath))
            .put("time", JSONObject().put("start_ms", 8).put("duration_ms", 17))
            .put("transform", JSONObject().put("center", JSONObject().put("x", 0.5).put("y", 0.06))
                .put("size", JSONObject().put("width", 0.1).put("height", 0.08)))
        val processor = MpAndroidPlatformMediaCompositionProcessor(context)
        for (fps in listOf(1, 24, 29, 60, 240)) {
            val output = File(tempDir, "timeline-$fps.mp4")
            processor.composeMediaJson(compositionRequest(input, output, fps = fps, overlay = overlay))
            val samples = videoSampleTimes(output)
            assertEquals("Actual frame count for a 250 ms clip at $fps fps", (fps + 3) / 4, samples.size)
            val ideal = samples.indices.map { (it * 1_000_000L + fps / 2) / fps }
            assertTrue("Expected regular $fps fps timestamps $ideal, got $samples",
                samples.zip(ideal).all { (actual, expected) -> kotlin.math.abs(actual - expected) <= 2L })
            assertEquals(setOf(MediaFormat.MIMETYPE_VIDEO_AVC, MediaFormat.MIMETYPE_AUDIO_AAC), trackFormats(output))
            assertTrue(frameBrightness(output, 0, 0.06f) < 30)
            if (fps == 60) {
                assertTrue("The synthesized 16.7 ms picture shows the overlay", frameBrightness(output, 16_667, 0.06f) > 195)
                assertTrue("The overlay ends before the next picture", frameBrightness(output, 33_333, 0.06f) < 30)
            }
        }
    }

    /** Verifies the displayed portrait canvas and actual AAC re-encoding from an AMR input. */
    @Test
    fun testComposesPortraitVideoAndConvertsItsAudioToAac() {
        val input = checkNotNull(copyInstrumentationAssetToCache("mp-transcode-h264-amr.mp4"))
        val output = File(tempDir, "portrait-composed.mp4")
        assertEquals(setOf(MediaFormat.MIMETYPE_VIDEO_AVC, MediaFormat.MIMETYPE_AUDIO_AMR_NB), trackFormats(input))
        MpAndroidPlatformMediaCompositionProcessor(context).composeMediaJson(compositionRequest(input, output, 240, 320))
        assertEquals(setOf(MediaFormat.MIMETYPE_VIDEO_AVC, MediaFormat.MIMETYPE_AUDIO_AAC), trackFormats(output))
        val reader = MediaMetadataRetriever()
        try {
            reader.setDataSource(output.absolutePath)
            val frame = checkNotNull(reader.getFrameAtTime(80_000, MediaMetadataRetriever.OPTION_CLOSEST))
            try {
                assertEquals(240, frame.width)
                assertEquals(320, frame.height)
            } finally {
                frame.recycle()
            }
        } finally {
            reader.release()
        }
    }

    /** Checks that disabling source audio produces one AVC track with no AAC stream. */
    @Test
    fun testComposesMutedVideo() {
        val input = checkNotNull(copyInstrumentationAssetToCache("mp-transcode-hevc-aac.mp4"))
        val output = File(tempDir, "muted-composed.mp4")
        MpAndroidPlatformMediaCompositionProcessor(context).composeMediaJson(
            compositionRequest(input, output, audioCodec = "none"),
        )
        assertEquals(setOf(MediaFormat.MIMETYPE_VIDEO_AVC), trackFormats(output))
    }

    /** Forcing a deadline leaves neither a published result nor an intermediate export. */
    @Test
    fun testCompositionTimeoutCleansItsDraft() {
        val input = checkNotNull(copyInstrumentationAssetToCache("mp-transcode-hevc-aac.mp4"))
        val output = File(tempDir, "timed-out-composition.mp4")
        val processor = MpAndroidPlatformMediaCompositionProcessor(context, timeoutSeconds = 0)
        try {
            processor.composeMediaJson(compositionRequest(input, output))
            throw AssertionError("Timed out composition returned success")
        } catch (_: TimeoutException) {
            assertTrue(!output.exists())
            assertTrue(checkNotNull(tempDir.list()).none { it.startsWith(".mp-compose-") })
            assertTrue(!processor.cancelCompositionTask("android-composition-test"))
        }
    }

    /** Builds an app-session timeline envelope using the paths supplied after SDK staging. */
    private fun compositionRequest(
        input: File, output: File, width: Int = 320, height: Int = 240, audioCodec: String = "aac",
        fps: Int? = null, overlay: JSONObject? = null,
    ): String {
        val canvas = JSONObject().put("width", width).put("height", height)
        val time = JSONObject().put("start_ms", 0).put("duration_ms", 250).put("source_start_ms", 200)
        val tracks = org.json.JSONArray().put(JSONObject().put("id", "base").put("kind", "video")
            .put("source", JSONObject().put("local_path", input.absolutePath)).put("time", time))
        if (overlay != null) tracks.put(overlay)
        val timeline = JSONObject().put("duration_ms", 250).put("canvas", canvas).put("tracks", tracks)
        val outputOptions = JSONObject().put("container", "mp4").put("resolution", canvas).put("audio_codec", audioCodec)
        if (fps != null) outputOptions.put("fps", fps)
        val request = JSONObject().put("op", "compose").put("timeline", timeline)
            .put("output", outputOptions)
            .put("options", JSONObject().put("app_session", true))
        return JSONObject().put("task_id", "android-composition-test").put("request_json", request.toString())
            .put("output_local_path", output.absolutePath).toString()
    }

    /** Decodes one real output frame and samples the requested height at its horizontal center. */
    private fun frameBrightness(file: File, timeUs: Long, height: Float): Int {
        val reader = MediaMetadataRetriever()
        try {
            reader.setDataSource(file.absolutePath)
            val frame = checkNotNull(reader.getFrameAtTime(timeUs, MediaMetadataRetriever.OPTION_CLOSEST))
            return try {
                android.graphics.Color.red(frame.getPixel(frame.width / 2, (frame.height * height).toInt()))
            } finally {
                frame.recycle()
            }
        } finally {
            reader.release()
        }
    }

    /** Reads stream MIME types directly from an input or output file. */
    private fun trackFormats(file: File): Set<String> =
        mediaFormats(file).mapNotNull { it.getString(MediaFormat.KEY_MIME) }.toSet()

    /** Reads the muxed stream metadata without invoking a decoder. */
    private fun mediaFormats(file: File): List<MediaFormat> {
        val extractor = MediaExtractor()
        try {
            extractor.setDataSource(file.absolutePath)
            return (0 until extractor.trackCount).map(extractor::getTrackFormat)
        } finally {
            extractor.release()
        }
    }

    /** Reads display timestamps from actual video samples rather than estimated track metadata. */
    private fun videoSampleTimes(file: File): List<Long> {
        val extractor = MediaExtractor()
        try {
            extractor.setDataSource(file.absolutePath)
            val videoTrack = (0 until extractor.trackCount).single {
                extractor.getTrackFormat(it).getString(MediaFormat.KEY_MIME)?.startsWith("video/") == true
            }
            extractor.selectTrack(videoTrack)
            return buildList {
                while (extractor.sampleTime >= 0) {
                    add(extractor.sampleTime)
                    extractor.advance()
                }
            }.sorted()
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
