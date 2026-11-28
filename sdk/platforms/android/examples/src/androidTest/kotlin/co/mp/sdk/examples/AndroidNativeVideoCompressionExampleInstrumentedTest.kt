package co.mp.sdk.examples

import android.media.MediaExtractor
import android.media.MediaFormat
import android.media.MediaMetadataRetriever
import android.graphics.Color
import android.graphics.drawable.BitmapDrawable
import android.widget.ImageView
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import co.mp.sdk.AuthManager
import co.mp.sdk.FileClient
import co.mp.sdk.FileManager
import co.mp.sdk.animation.MpAnimationPlayerController
import co.mp.sdk.animation.MpAnimationPlayerView
import co.mp.sdk.animation.MpMediaEngineCapabilities
import co.mp.sdk.animation.MpWebmEmojiFrameSequence
import co.mp.sdk.animation.MpWebmEmojiPlayerView
import co.mp.sdk.media.nativecompressor.MpNativeVideoCompressor
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.util.HashSet
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

@RunWith(AndroidJUnit4::class)
class AndroidNativeVideoCompressionExampleInstrumentedTest {
    @Test
    fun nativeVideoCompressionDemoAssetRunsThroughExampleRequest() {
        runNativeVideoDemoRequest(
            outputFileName = "example-native-compressed.mp4",
            expectScaledOutput = true,
            requestJson = { input, output ->
                AndroidExampleActivity.createNativeVideoCompressionDemoRequestJson(
                    inputPath = input.absolutePath,
                    outputPath = output.absolutePath,
                )
            },
        )
    }

    @Test
    fun nativeVideoTranscodeDemoAssetRunsThroughExampleRequest() {
        runNativeVideoDemoRequest(
            outputFileName = "example-native-transcoded.mp4",
            expectScaledOutput = false,
            requestJson = { input, output ->
                AndroidExampleActivity.createNativeVideoCompressionDemoRequestJson(
                    inputPath = input.absolutePath,
                    outputPath = output.absolutePath,
                    quality = "high",
                    keepOriginalResolution = true,
                )
            },
        )
    }

    @Test
    fun tgsDemoAssetRendersFirstFrameThroughGluePlayer() {
        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        val bytes = context.assets.open("animation_emoji/20.tgs").use { it.readBytes() }
        val renderedFrames = AtomicInteger(0)
        val renderedVisibleFrames = AtomicInteger(0)
        val controller = MpAnimationPlayerController()
        try {
            controller.onFrame = { bitmap, _ ->
                assertTrue(bitmap.width > 0)
                assertTrue(bitmap.height > 0)
                if (bitmap.hasVisibleAnimationPixels()) {
                    renderedVisibleFrames.incrementAndGet()
                }
                renderedFrames.incrementAndGet()
            }
            val metadata = controller.load(bytes, "android-instrumented-20.tgs")
            assertTrue(metadata.frameCount > 0)
            assertTrue(metadata.width > 0)
            assertTrue(metadata.height > 0)
            assertTrue(
                "TGS load should render a non-dark first frame through native rlottie; fallback/mock frames are not acceptable for the demo",
                renderedVisibleFrames.get() > 0,
            )
        } finally {
            controller.close()
        }
    }

    @Test
    fun animationPlayerViewKeepsFixedCanvasAndStillDisplaysWhenAppObservesFrames() {
        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        instrumentation.runOnMainSync {
            val view = MpAnimationPlayerView(context)
            var observedFrames = 0

            assertFalse("animation player canvas must not resize from frame intrinsic size", view.adjustViewBounds)
            assertEquals(ImageView.ScaleType.FIT_CENTER, view.scaleType)

            view.playerController.onFrame = { _, _ ->
                observedFrames += 1
            }
            val metadata = view.loadAsset("animation_emoji/20.tgs")

            assertTrue(metadata.frameCount > 0)
            assertTrue("external frame observer should still be called", observedFrames > 0)
            assertNotNull("SDK view must keep its own frame-to-image rendering callback", view.drawable)
            val drawable = view.drawable as BitmapDrawable
            assertTrue("SDK view should display visible TGS pixels", drawable.bitmap.hasVisibleAnimationPixels())
            view.playerController.close()
        }
    }

    @Test
    fun webmCustomEmojiDemoAssetDecodesFrameSequenceFromImportedLocalCache() = runBlocking {
        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        val authManager = AuthManager("https://api.example.com")
        val fileClient = FileClient("https://api.example.com", authManager)
        val manager = FileManager.create(fileClient)
        try {
            val capabilities = MpMediaEngineCapabilities.fromJson(manager.ffmpegProbeJson())
            assertTrue(capabilities.unavailableReason, capabilities.canDecodeWebmVp9)

            val localWebm = File(context.cacheDir, "WEBM_AgADLT8AAgiT0Uk.webm")
            context.assets.open("animation_emoji/WEBM_AgADLT8AAgiT0Uk.webm").use { input ->
                localWebm.outputStream().use { output -> input.copyTo(output) }
            }
            assertTrue(localWebm.length() > 0L)

            val fileId = manager.importLocalMediaFile(
                localWebm.absolutePath,
                "android-instrumented-webm-custom-emoji",
            )
            val manifest = manager.decodeCachedWebmRgbaFrameSequenceJson(fileId, 8u, 33u)
            val sequence = MpWebmEmojiFrameSequence.fromJson(manifest)
            assertTrue(sequence.frameRecords.isNotEmpty())
            assertTrue(sequence.frameRecords.first().width ?: 0 > 0)
            assertTrue(sequence.frameRecords.first().height ?: 0 > 0)
            assertTrue(File(sequence.frameRecords.first().path).exists())
        } finally {
            manager.close()
            fileClient.close()
            authManager.close()
        }
    }

    @Test
    fun webmEmojiPlayerViewKeepsFixedCanvasAndStillDisplaysWhenAppObservesFrames() = runBlocking {
        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        val authManager = AuthManager("https://api.example.com")
        val fileClient = FileClient("https://api.example.com", authManager)
        val manager = FileManager.create(fileClient)
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        try {
            val localWebm = File(context.cacheDir, "WEBM_AgADLT8AAgiT0Uk.webm")
            context.assets.open("animation_emoji/WEBM_AgADLT8AAgiT0Uk.webm").use { input ->
                localWebm.outputStream().use { output -> input.copyTo(output) }
            }
            val fileId = manager.importLocalMediaFile(localWebm.absolutePath, "android-view-webm-custom-emoji")
            val manifest = manager.decodeCachedWebmRgbaFrameSequenceJson(fileId, 8u, 33u)

            instrumentation.runOnMainSync {
                val view = MpWebmEmojiPlayerView(context)
                var observedFrames = 0

                assertFalse("WebM emoji player canvas must not resize from frame intrinsic size", view.adjustViewBounds)
                assertEquals(ImageView.ScaleType.FIT_CENTER, view.scaleType)

                view.playerController.onFrame = { _, _ ->
                    observedFrames += 1
                }
                val sequence = view.loadFrameSequence(manifest)

                assertTrue(sequence.frameRecords.isNotEmpty())
                assertTrue("external frame observer should still be called", observedFrames > 0)
                assertNotNull("SDK view must keep its own frame-to-image rendering callback", view.drawable)
                val drawable = view.drawable as BitmapDrawable
                assertTrue("SDK view should display visible WebM pixels", drawable.bitmap.hasVisibleAnimationPixels())
                view.playerController.close()
            }
        } finally {
            manager.close()
            fileClient.close()
            authManager.close()
        }
    }

    private fun runNativeVideoDemoRequest(
        outputFileName: String,
        expectScaledOutput: Boolean,
        requestJson: (File, File) -> String,
    ) {
        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        val input = File(context.cacheDir, "example-demos-video.mov")
        context.assets.open("media/demos_video.mov").use { source ->
            input.outputStream().use { destination ->
                source.copyTo(destination)
            }
        }
        assertTrue(input.length() > 0L)

        val output = File(context.cacheDir, outputFileName)
        if (output.exists()) {
            output.delete()
        }

        val latch = CountDownLatch(1)
        var resultJson = "{}"

        MpNativeVideoCompressor(context).startCompressionJson(
            requestJson = requestJson(input, output),
            onProgress = {},
            completion = {
                resultJson = it
                latch.countDown()
            },
        )

        assertTrue("native video compression demo did not finish", latch.await(120, TimeUnit.SECONDS))
        val result = JSONObject(resultJson)
        assertEquals("completed", result.getString("status"))
        assertEquals("native-light-compressor", result.getString("engine"))
        assertTrue(output.exists())
        assertTrue(output.length() > 0L)

        val inputMetadata = readVideoMetadata(input)
        val outputMetadata = readVideoMetadata(output)
        assertEquals("video/avc", outputMetadata.mime)
        assertTrue("output duration should be playable", outputMetadata.durationMs > 0)
        assertTrue("output width should be reported", outputMetadata.width > 0)
        assertTrue("output height should be reported", outputMetadata.height > 0)
        if (expectScaledOutput) {
            assertTrue(
                "LightCompressor path should rescale the compressed fixture, input=${inputMetadata.width}x${inputMetadata.height}, output=${outputMetadata.width}x${outputMetadata.height}",
                outputMetadata.width != inputMetadata.width || outputMetadata.height != inputMetadata.height,
            )
        } else {
            assertDimensionNear(inputMetadata.width, outputMetadata.width)
            assertDimensionNear(inputMetadata.height, outputMetadata.height)
        }
    }

    private data class VideoMetadata(
        val width: Int,
        val height: Int,
        val durationMs: Long,
        val mime: String?,
    )

    private fun readVideoMetadata(file: File): VideoMetadata {
        val retriever = MediaMetadataRetriever()
        return try {
            retriever.setDataSource(file.absolutePath)
            VideoMetadata(
                width = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH)?.toIntOrNull() ?: 0,
                height = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT)?.toIntOrNull() ?: 0,
                durationMs = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION)?.toLongOrNull() ?: 0L,
                mime = readVideoTrackMime(file),
            )
        } finally {
            retriever.release()
        }
    }

    private fun readVideoTrackMime(file: File): String? {
        val extractor = MediaExtractor()
        return try {
            extractor.setDataSource(file.absolutePath)
            (0 until extractor.trackCount)
                .map { extractor.getTrackFormat(it) }
                .firstOrNull { it.getString(MediaFormat.KEY_MIME)?.startsWith("video/") == true }
                ?.getString(MediaFormat.KEY_MIME)
        } finally {
            extractor.release()
        }
    }

    private fun assertDimensionNear(expected: Int, actual: Int) {
        assertTrue(
            "expected encoded dimension to stay near $expected but was $actual",
            kotlin.math.abs(expected - actual) <= 16,
        )
    }

    private fun android.graphics.Bitmap.hasVisibleAnimationPixels(): Boolean {
        val widthStep = (width / 16).coerceAtLeast(1)
        val heightStep = (height / 16).coerceAtLeast(1)
        var visibleSamples = 0
        val sampleKeys = HashSet<Int>()
        var y = 0
        while (y < height) {
            var x = 0
            while (x < width) {
                val color = getPixel(x, y)
                if (
                    Color.alpha(color) > 8 &&
                    (Color.red(color) > 24 || Color.green(color) > 24 || Color.blue(color) > 24)
                ) {
                    visibleSamples += 1
                    sampleKeys.add(
                        (Color.red(color) / 16 shl 8) or
                            (Color.green(color) / 16 shl 4) or
                            (Color.blue(color) / 16),
                    )
                    if (visibleSamples >= 3 && sampleKeys.size >= 2) {
                        return true
                    }
                }
                x += widthStep
            }
            y += heightStep
        }
        return false
    }
}
