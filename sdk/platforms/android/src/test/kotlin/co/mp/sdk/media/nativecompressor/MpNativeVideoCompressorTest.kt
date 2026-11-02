package co.mp.sdk.media.nativecompressor

import org.json.JSONObject
import org.junit.Assert.assertEquals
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
}
