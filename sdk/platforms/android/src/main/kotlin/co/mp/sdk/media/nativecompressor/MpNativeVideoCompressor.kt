package co.mp.sdk.media.nativecompressor

import android.content.Context
import co.mp.sdk.media.nativecompressor.light.LightCompressorAdapter
import co.mp.sdk.media.nativecompressor.light.NativeCompressionCancellationToken
import org.json.JSONObject
import java.util.UUID

class MpNativeVideoCompressionHandle(
    val taskId: String,
    private val cancelBlock: () -> Unit,
) {
    fun cancel() = cancelBlock()
}

class MpNativeVideoCompressor(
    context: Context,
) {
    private val appContext: Context = context.applicationContext

    fun probeCapabilitiesJson(): String = companionCapabilitiesJson()

    fun startCompressionJson(
        requestJson: String,
        onProgress: (String) -> Unit,
        completion: (String) -> Unit,
    ): MpNativeVideoCompressionHandle {
        val taskId = "native-video:${UUID.randomUUID()}"
        val request = NativeVideoCompressionRequest.parse(requestJson)
        val token = NativeCompressionCancellationToken()
        LightCompressorAdapter(appContext).start(
            taskId = taskId,
            request = request,
            token = token,
            onProgress = onProgress,
            completion = completion,
        )
        return MpNativeVideoCompressionHandle(taskId) {
            token.cancel()
        }
    }

    fun applicationContext(): Context = appContext

    companion object {
        fun probeCapabilitiesJson(): String = companionCapabilitiesJson()

        private fun companionCapabilitiesJson(): String =
            JSONObject()
                .put("engine", "native-light-compressor")
                .put("engine_role", "optional-native")
                .put("sdk_core_media_default", "linked-ffmpeg")
                .put("platform", "android")
                .put("available", true)
                .put("video_codec", "h264")
                .put("container", "mp4")
                .put("resolution_presets", listOf("240p", "360p", "480p", "720p", "1080p"))
                .put("min_sdk", 21)
                .toString()
    }
}
