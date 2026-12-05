package co.mp.sdk.media.nativecompressor

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class MpNativeVideoCompressorTest {
    @Test
    fun `capabilities json describes android native compressor`() {
        val json = MpNativeVideoCompressor.probeCapabilitiesJson()
        val value = JSONObject(json)

        assertEquals("native-light-compressor", value.getString("engine"))
        assertEquals("android", value.getString("platform"))
        assertEquals("h264", value.getString("video_codec"))
        assertEquals("linked-ffmpeg", value.getString("sdk_core_media_default"))
        assertEquals("optional-native", value.getString("engine_role"))
        assertTrue(value.getInt("min_sdk") <= 21)
    }

    @Test
    fun `application jobs require a real reencode and convert bitrate to codec units`() {
        val options = AndroidPlatformMediaProcessorOptions.compressionOptions(JSONObject()
            .put("keep_original_when_smaller", false)
            .put("target_bitrate", 1_400_000)
            .put("resolution_preset", "480p"))

        assertFalse(options.getBoolean("is_min_bitrate_check_enabled"))
        assertEquals(2, options.getInt("video_bitrate"))
        assertEquals("480p", options.getString("resolution_preset"))
        assertTrue(AndroidPlatformMediaProcessorOptions.compressionOptions(JSONObject())
            .getBoolean("is_min_bitrate_check_enabled"))
    }
}
