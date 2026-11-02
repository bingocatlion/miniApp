package co.mp.sdk

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test

class MpAndroidFileResourceFacadeNativeVideoTest {
    @Test
    fun `native compressed upload request uses LightCompressor local file output`() {
        val json = MpAndroidFileResourceFacade.createNativeVideoCompressionRequestJson(
            inputPath = "/tmp/input.mov",
            outputPath = "/tmp/output.mp4",
            compressionOptionsJson = JSONObject()
                .put("quality", "low")
                .put("resolution_preset", "480p")
                .put("disable_audio", true)
                .toString(),
        )

        val root = JSONObject(json)
        val input = root.getJSONObject("input")
        val output = root.getJSONObject("output")
        val options = root.getJSONObject("options")

        assertEquals("local_file", input.getString("kind"))
        assertEquals("/tmp/input.mov", input.getString("local_path"))
        assertEquals("local_file", output.getString("kind"))
        assertEquals("/tmp/output.mp4", output.getString("local_path"))
        assertEquals("low", options.getString("quality"))
        assertEquals("480p", options.getString("resolution_preset"))
        assertEquals(true, options.getBoolean("disable_audio"))
        assertEquals("mp4", options.getString("output_container"))
    }

    @Test
    fun `native compressed upload strips rust transcode options before SDK upload`() {
        val sanitized = MpAndroidFileResourceFacade.uploadOptionsWithoutRustTranscode(
            JSONObject()
                .put("cover", JSONObject().put("cover_quality", 72))
                .put("transcode", JSONObject().put("policy", "ForceSdkFfmpeg"))
                .toString(),
        )

        val root = JSONObject(sanitized)
        assertFalse(root.has("transcode"))
        assertEquals(72, root.getJSONObject("cover").getInt("cover_quality"))
    }

    @Test
    fun `native cover extraction request uses compressed video output`() {
        val json = MpAndroidFileResourceFacade.createNativeVideoThumbnailRequestJson(
            inputPath = "/tmp/compressed.mp4",
            outputPath = "/tmp/cover.jpg",
            thumbnailOptionsJson = JSONObject()
                .put("format", "jpg")
                .put("quality", 72)
                .put("time_ms", 500)
                .toString(),
        )

        val root = JSONObject(json)
        val input = root.getJSONObject("input")
        val output = root.getJSONObject("output")
        val options = root.getJSONObject("options")

        assertEquals("local_file", input.getString("kind"))
        assertEquals("/tmp/compressed.mp4", input.getString("local_path"))
        assertEquals("local_file", output.getString("kind"))
        assertEquals("/tmp/cover.jpg", output.getString("local_path"))
        assertEquals("jpg", options.getString("format"))
        assertEquals(72, options.getInt("quality"))
        assertEquals(500L, options.getLong("time_ms"))
    }

    @Test
    fun `native compression progress is forwarded to SDK progress listener`() {
        val listener = RecordingProgressListener()

        MpAndroidFileResourceFacade.forwardNativeCompressionProgress(
            JSONObject()
                .put("status", "running")
                .put("progress", 42.7)
                .toString(),
            listener,
        )

        assertEquals(42UL, listener.progressCurrent.single())
        assertEquals(100UL, listener.progressTotal.single())
    }

    private class RecordingProgressListener : ProgressListener {
        val progressCurrent = mutableListOf<ULong>()
        val progressTotal = mutableListOf<ULong>()

        override fun onCancelled() = Unit

        override fun onCompleted() = Unit

        override fun onError(errorMessage: String) = Unit

        override fun onProgress(current: ULong, total: ULong) {
            progressCurrent += current
            progressTotal += total
        }

        override fun onProgressWithSpeed(current: ULong, total: ULong, speedBytesPerSec: Double) = Unit

        override fun onStageChanged(stageName: String, stageDescription: String) = Unit
    }
}
