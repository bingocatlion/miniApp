package co.mp.sdk.examples

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class AndroidNativeVideoCompressionExampleTest {
    @Test
    fun `p2p demo endpoint id is stable unique and does not expose full android id`() {
        val first = AndroidExampleActivity.createP2pDemoEndpointId(
            modelName = "Moto G100",
            androidId = "1234567890abcdef",
            installId = "ignored-install",
            appId = -42L,
            localAccountId = 1001L,
            localDeviceId = 7L,
        )
        val second = AndroidExampleActivity.createP2pDemoEndpointId(
            modelName = "Moto G100",
            androidId = "fedcba0987654321",
            installId = "ignored-install",
            appId = -42L,
            localAccountId = 1001L,
            localDeviceId = 7L,
        )

        assertEquals("android-moto-g100-abcdef-app-42-a1001-d7", first)
        assertEquals("android-moto-g100-654321-app-42-a1001-d7", second)
        assertTrue(first != second)
        assertTrue(!first.contains("1234567890abcdef"))
    }

    @Test
    fun `p2p demo endpoint id falls back to install id when android id is missing`() {
        val endpoint = AndroidExampleActivity.createP2pDemoEndpointId(
            modelName = "Redmi 14R",
            androidId = null,
            installId = "demo-install-ABCDEF",
            appId = 1L,
            localAccountId = 7002L,
            localDeviceId = 2L,
        )

        assertEquals("android-redmi-14r-abcdef-app1-a7002-d2", endpoint)
    }

    @Test
    fun `p2p chat demo config accepts negative same-server app id`() {
        val config = AndroidExampleActivity.createP2pChatDemoConfig(
            storagePath = "/tmp/mp-demo",
            appId = -42L,
            serverUrl = "ws://127.0.0.1:8080/ws",
        )

        assertEquals(-42L, config.appId)
        assertEquals("ws://127.0.0.1:8080/ws", config.apiEndpoint)
        assertEquals("ws://127.0.0.1:8080/ws", config.messagingServerUrl)
        assertTrue(config.allowPlaceholderRpcTransport)
    }

    @Test
    fun `p2p chat demo endpoint prefers messaging server url`() {
        val config = AndroidExampleActivity.createP2pChatDemoConfig(
            storagePath = "/tmp/mp-demo",
            appId = 7L,
            serverUrl = "wss://chat.example.com/ws",
        )

        assertEquals("wss://chat.example.com/ws", AndroidExampleActivity.resolveP2pMessagingEndpoint(config))
    }

    @Test
    fun `p2p chat demo config can be auto discovered without backend url`() {
        val config = AndroidExampleActivity.createP2pChatDemoConfig(
            storagePath = "/tmp/mp-demo",
            appId = -42L,
            serverUrl = "",
        )

        assertEquals(-42L, config.appId)
        assertEquals(AndroidExampleActivity.P2P_AUTO_DISCOVERY_ENDPOINT, config.apiEndpoint)
        assertEquals(AndroidExampleActivity.P2P_AUTO_DISCOVERY_ENDPOINT, config.messagingServerUrl)
        assertEquals(AndroidExampleActivity.P2P_AUTO_DISCOVERY_ENDPOINT, AndroidExampleActivity.resolveP2pMessagingEndpoint(config))
    }

    @Test
    fun `native video compression demo request uses local mp4 output`() {
        val json = AndroidExampleActivity.createNativeVideoCompressionDemoRequestJson(
            inputPath = "/tmp/demos_video.mov",
            outputPath = "/tmp/mp-demo-compressed.mp4",
        )

        val root = JSONObject(json)
        val input = root.getJSONObject("input")
        val output = root.getJSONObject("output")
        val options = root.getJSONObject("options")

        assertEquals("local_file", input.getString("kind"))
        assertEquals("/tmp/demos_video.mov", input.getString("local_path"))
        assertEquals("local_file", output.getString("kind"))
        assertEquals("/tmp/mp-demo-compressed.mp4", output.getString("local_path"))
        assertEquals("medium", options.getString("quality"))
        assertEquals("720p", options.getString("resolution_preset"))
        assertEquals("mp4", options.getString("output_container"))
        assertTrue(options.getBoolean("is_min_bitrate_check_enabled"))
    }

    @Test
    fun `native video transcode demo request keeps original resolution and emits mp4`() {
        val json = AndroidExampleActivity.createNativeVideoCompressionDemoRequestJson(
            inputPath = "/tmp/demos_video.mov",
            outputPath = "/tmp/mp-demo-transcoded.mp4",
            quality = "high",
            keepOriginalResolution = true,
        )

        val root = JSONObject(json)
        val options = root.getJSONObject("options")

        assertEquals("high", options.getString("quality"))
        assertEquals("720p", options.getString("resolution_preset"))
        assertEquals("mp4", options.getString("output_container"))
        assertTrue(options.getBoolean("keep_original_resolution"))
    }

    @Test
    fun `native video demo request accepts selected quality and resolution preset`() {
        val json = AndroidExampleActivity.createNativeVideoCompressionDemoRequestJson(
            inputPath = "/tmp/demos_video.mov",
            outputPath = "/tmp/mp-demo-compressed-240p.mp4",
            quality = "very_low",
            keepOriginalResolution = false,
            resolutionPreset = "240p",
        )

        val options = JSONObject(json).getJSONObject("options")

        assertEquals("very_low", options.getString("quality"))
        assertEquals("240p", options.getString("resolution_preset"))
    }

    @Test
    fun `sdk ffmpeg demo request uses cached file and selected quality`() {
        val json = AndroidExampleActivity.createSdkFfmpegVideoEditorRequestJson(
            op = "scale",
            inputFileId = "android-demo-sdk-ffmpeg-video",
            quality = "low",
            resolutionPreset = "480p",
        )

        val root = JSONObject(json)
        val input = root.getJSONObject("input")
        val options = root.getJSONObject("options")

        assertEquals("scale", root.getString("op"))
        assertEquals("cached_file", input.getString("kind"))
        assertEquals("android-demo-sdk-ffmpeg-video", input.getString("file_id"))
        assertEquals("h264", options.getString("video_codec"))
        assertEquals("copy", options.getString("audio_codec"))
        assertEquals("mp4", options.getString("container"))
        assertEquals("low", options.getString("quality"))
        assertEquals("480p", options.getString("resolution_preset"))
        assertTrue(options.getBoolean("is_min_bitrate_check_enabled"))
    }

    @Test
    fun `sdk ffmpeg demo request supports local file input`() {
        val json = AndroidExampleActivity.createSdkFfmpegVideoEditorRequestJson(
            op = "transcode",
            inputLocalPath = "/tmp/demos_video.mov",
            quality = "medium",
            resolutionPreset = "720p",
            audioCodec = "none",
        )

        val root = JSONObject(json)
        val input = root.getJSONObject("input")
        val options = root.getJSONObject("options")

        assertEquals("transcode", root.getString("op"))
        assertEquals("local_file", input.getString("kind"))
        assertEquals("/tmp/demos_video.mov", input.getString("local_path"))
        assertEquals("h264", options.getString("video_codec"))
        assertEquals("none", options.getString("audio_codec"))
        assertEquals("mp4", options.getString("container"))
    }

    @Test
    fun `sdk ffmpeg demo plan prefers mp4 when h264 is available`() {
        val plan = AndroidExampleActivity.createSdkFfmpegVideoEditorPlan(
            preferredOp = "transcode",
            inputLocalPath = "/tmp/demos_video.mov",
            quality = "medium",
            resolutionPreset = "720p",
            probeJson = JSONObject()
                .put("linked", true)
                .put("has_h264_encoder", true)
                .put("has_libx264_encoder", false)
                .put("has_h264_videotoolbox_encoder", false)
                .put("has_libvpx_vp9_encoder", true)
                .toString(),
        )

        val request = JSONObject(plan.requestJson)

        assertEquals("transcode", plan.op)
        assertEquals("mp4", plan.container)
        assertEquals("h264", plan.videoCodec)
        assertEquals(null, plan.fallbackReason)
        assertEquals("transcode", request.getString("op"))
        assertEquals("local_file", request.getJSONObject("input").getString("kind"))
        assertEquals("mp4", request.getJSONObject("options").getString("container"))
        assertEquals("none", request.getJSONObject("options").getString("audio_codec"))
    }

    @Test
    fun `sdk ffmpeg demo plan falls back to webm when h264 is unavailable`() {
        val plan = AndroidExampleActivity.createSdkFfmpegVideoEditorPlan(
            preferredOp = "scale",
            inputFileId = "android-demo-sdk-ffmpeg-video",
            quality = "medium",
            resolutionPreset = "720p",
            probeJson = JSONObject()
                .put("linked", true)
                .put("has_h264_encoder", false)
                .put("has_libx264_encoder", false)
                .put("has_h264_videotoolbox_encoder", false)
                .put("has_libvpx_vp9_encoder", true)
                .toString(),
        )

        val request = JSONObject(plan.requestJson)
        val options = request.getJSONObject("options")

        assertEquals("export_webm", plan.op)
        assertEquals("webm", plan.container)
        assertEquals("vp9", plan.videoCodec)
        assertTrue(plan.fallbackReason!!.contains("libvpx-vp9"))
        assertEquals("export_webm", request.getString("op"))
        assertEquals("vp9", options.getString("video_codec"))
        assertEquals("none", options.getString("audio_codec"))
        assertEquals("webm", options.getString("container"))
    }
}
