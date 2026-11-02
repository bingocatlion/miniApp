package co.mp.sdk.media.nativecompressor

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class NativeVideoCompressionModelsTest {
    @Test
    fun `request parses json options`() {
        val json = """
            {
              "input": {"kind": "local_file", "local_path": "/tmp/input.mp4"},
              "output": {"kind": "local_file", "local_path": "/tmp/output.mp4"},
              "options": {
                "quality": "medium",
                "is_min_bitrate_check_enabled": true,
                "video_bitrate_mbps": 5,
                "disable_audio": false,
                "max_width": 720,
                "max_height": 1280,
                "output_container": "mp4"
              }
            }
        """.trimIndent()

        val request = NativeVideoCompressionRequest.parse(json)

        assertEquals("/tmp/input.mp4", request.input.localPath)
        assertEquals("/tmp/output.mp4", request.output.localPath)
        assertEquals(NativeVideoCompressionQuality.MEDIUM, request.options.quality)
        assertEquals(5, request.options.videoBitrateMbps)
        assertEquals(720, request.options.maxWidth)
        assertEquals(1280, request.options.maxHeight)
    }

    @Test
    fun `request parses content uri input and app cache output`() {
        val json = """
            {
              "input": {"kind": "content_uri", "uri": "content://media/external/video/media/1"},
              "output": {"kind": "app_cache", "file_name": "compressed.mp4"},
              "options": {"quality": "low", "disable_audio": true}
            }
        """.trimIndent()

        val request = NativeVideoCompressionRequest.parse(json)

        assertEquals("content_uri", request.input.kind)
        assertEquals("content://media/external/video/media/1", request.input.uri)
        assertEquals("app_cache", request.output.kind)
        assertEquals("compressed.mp4", request.output.fileName)
        assertEquals(NativeVideoCompressionQuality.LOW, request.options.quality)
        assertEquals(true, request.options.disableAudio)
    }

    @Test
    fun `request parses resolution preset`() {
        val json = """
            {
              "input": {"kind": "local_file", "local_path": "/tmp/input.mp4"},
              "output": {"kind": "local_file", "local_path": "/tmp/output.mp4"},
              "options": {"resolution_preset": "720p", "quality": "medium"}
            }
        """.trimIndent()

        val request = NativeVideoCompressionRequest.parse(json)

        assertEquals(NativeVideoResolutionPreset.P720, request.options.resolutionPreset)
        assertEquals(1280, request.options.resolutionPreset?.maxWidth)
        assertEquals(720, request.options.resolutionPreset?.maxHeight)
    }

    @Test
    fun `resolution preset resolves as max bounds unless explicit or original resolution wins`() {
        assertEquals(
            NativeVideoTargetSize(854, 480),
            NativeVideoCompressionOptions(quality = NativeVideoCompressionQuality.MEDIUM).copy(
                resolutionPreset = NativeVideoResolutionPreset.P480,
            ).targetSize(),
        )
        assertEquals(
            NativeVideoTargetSize(320, 240),
            NativeVideoCompressionOptions(quality = NativeVideoCompressionQuality.MEDIUM).copy(
                maxWidth = 320,
                maxHeight = 240,
                resolutionPreset = NativeVideoResolutionPreset.P1080,
            ).targetSize(),
        )
        assertEquals(
            null,
            NativeVideoCompressionOptions(quality = NativeVideoCompressionQuality.MEDIUM).copy(
                keepOriginalResolution = true,
                resolutionPreset = NativeVideoResolutionPreset.P720,
            ).targetSize(),
        )
    }

    @Test
    fun `quality policy copies source when source quality is below selected target`() {
        val decision = NativeVideoCompressionQualityPolicy.skipDecision(
            sourceBitrate = 1_500_000,
            sourceWidth = 640,
            sourceHeight = 360,
            options = NativeVideoCompressionOptions(
                quality = NativeVideoCompressionQuality.HIGH,
                resolutionPreset = NativeVideoResolutionPreset.P720,
            ),
        )

        assertEquals(
            NativeVideoCompressionSkipDecision.CopySource(
                NativeVideoCompressionSkipReason.SOURCE_QUALITY_BELOW_TARGET,
            ),
            decision,
        )
    }

    @Test
    fun `quality policy continues when selected preset can reduce source quality`() {
        val decision = NativeVideoCompressionQualityPolicy.skipDecision(
            sourceBitrate = 8_000_000,
            sourceWidth = 1920,
            sourceHeight = 1080,
            options = NativeVideoCompressionOptions(
                quality = NativeVideoCompressionQuality.MEDIUM,
                resolutionPreset = NativeVideoResolutionPreset.P480,
            ),
        )

        assertEquals(NativeVideoCompressionSkipDecision.Encode, decision)
    }

    @Test
    @org.junit.Ignore("demos/demos_video.mov is not in the repo (absent upstream too); re-enable with the dimina demo fixtures (f7)")
    fun `demo video fixture is available to local unit tests`() {
        val resourceUrl = javaClass.classLoader?.getResource("demos_video.mov")
        assertTrue("demos_video.mov must be packaged as a JVM test resource", resourceUrl != null)

        val fixture = File(resourceUrl!!.toURI())
        assertTrue("demos_video.mov must exist on disk", fixture.isFile)
        assertTrue("demos_video.mov must be non-empty", fixture.length() > 0L)

        val json = """
            {
              "input": {"kind": "local_file", "local_path": "${fixture.absolutePath}"},
              "output": {"kind": "local_file", "local_path": "/tmp/mp-native-compressed.mp4"},
              "options": {"quality": "medium", "disable_audio": false, "output_container": "mp4"}
            }
        """.trimIndent()

        val request = NativeVideoCompressionRequest.parse(json)

        assertEquals(fixture.absolutePath, request.input.localPath)
        assertEquals("mp4", request.options.outputContainer)
        assertEquals(false, request.options.disableAudio)
    }

    @Test
    fun `thumbnail request parses jpg quality and extraction time`() {
        val json = """
            {
              "input": {"kind": "local_file", "local_path": "/tmp/compressed.mp4"},
              "output": {"kind": "local_file", "local_path": "/tmp/cover.jpg"},
              "options": {"format": "jpg", "quality": 72, "time_ms": 500}
            }
        """.trimIndent()

        val request = NativeVideoThumbnailRequest.parse(json)

        assertEquals("/tmp/compressed.mp4", request.input.localPath)
        assertEquals("/tmp/cover.jpg", request.output.localPath)
        assertEquals(NativeVideoThumbnailFormat.JPG, request.options.format)
        assertEquals("image/jpeg", request.options.format.mimeType)
        assertEquals(72, request.options.clampedQuality)
        assertEquals(500L, request.options.timeMs)
    }

    @Test
    fun `platform media processor cover options accept rust and app json keys`() {
        val rustOptions = AndroidPlatformMediaProcessorOptions.coverOptions(
            org.json.JSONObject()
                .put("cover_format", "png")
                .put("cover_quality", 72)
                .put("cover_time_ms", 500),
        )
        assertEquals("png", rustOptions.getString("format"))
        assertEquals(72, rustOptions.getInt("quality"))
        assertEquals(500L, rustOptions.getLong("time_ms"))
        assertEquals(
            "image/png",
            AndroidPlatformMediaProcessorOptions.coverMimeType(
                org.json.JSONObject().put("cover_format", "png"),
            ),
        )

        val appOptions = AndroidPlatformMediaProcessorOptions.coverOptions(
            org.json.JSONObject()
                .put("format", "jpg")
                .put("quality", 63)
                .put("time_ms", 1200),
        )
        assertEquals("jpg", appOptions.getString("format"))
        assertEquals(63, appOptions.getInt("quality"))
        assertEquals(1200L, appOptions.getLong("time_ms"))
    }
}
