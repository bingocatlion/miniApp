package co.mp.sdk.media.nativecompressor

import android.content.Context
import co.mp.sdk.PlatformMediaProcessor
import co.mp.sdk.MpAndroidFileResourceFacade
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

class MpAndroidPlatformMediaProcessor @JvmOverloads constructor(
    context: Context,
    private val timeoutSeconds: Long = 180,
) : PlatformMediaProcessor {
    private val appContext: Context = context.applicationContext ?: context
    private val activeTasks = ConcurrentHashMap<String, MpNativeVideoCompressionHandle>()

    override fun cancelMediaTask(taskId: String) {
        activeTasks.remove(taskId)?.cancel()
    }

    override fun probeCapabilitiesJson(): String =
        MpNativeVideoCompressor(appContext).probeCapabilitiesJson()

    override fun processVideoUploadJson(requestJson: String): String {
        val request = JSONObject(requestJson)
        val taskId = request.optString("task_id", "platform-media:${UUID.randomUUID()}")
        val inputPath = request.requireString("input_local_path")
        val outputVideoPath = request.requireString("output_video_path")
        val outputCoverPath = request.requireString("output_cover_path")
        val transcodeOptions = request.optJSONObject("transcode_options") ?: JSONObject()
        val coverOptions = request.optJSONObject("cover_options") ?: JSONObject()

        val compressionRequest = MpAndroidFileResourceFacade.createNativeVideoCompressionRequestJson(
            inputPath = inputPath,
            outputPath = outputVideoPath,
            compressionOptionsJson = AndroidPlatformMediaProcessorOptions.compressionOptions(
                transcodeOptions,
            ).toString(),
        )
        val latch = CountDownLatch(1)
        var compressionResultJson = "{}"
        val handle = MpNativeVideoCompressor(appContext).startCompressionJson(
            requestJson = compressionRequest,
            onProgress = {},
            completion = {
                compressionResultJson = it
                latch.countDown()
            },
        )
        activeTasks[taskId] = handle
        try {
            val completed = latch.await(timeoutSeconds, TimeUnit.SECONDS)
            if (!completed) handle.cancel()
            require(completed) {
                "Native video compression timed out after ${timeoutSeconds}s"
            }
        } finally {
            activeTasks.remove(taskId)
        }
        val compressionResult = JSONObject(compressionResultJson)
        require(compressionResult.optString("status") == "completed") {
            "Native video compression failed: $compressionResultJson"
        }
        val finalVideoPath = compressionResult.optString("output_path", outputVideoPath)

        val thumbnailRequest = MpAndroidFileResourceFacade.createNativeVideoThumbnailRequestJson(
            inputPath = finalVideoPath,
            outputPath = outputCoverPath,
            thumbnailOptionsJson = AndroidPlatformMediaProcessorOptions.coverOptions(
                coverOptions,
            ).toString(),
        )
        val thumbnailResultJson =
            MpNativeVideoThumbnailExtractor(appContext).extractThumbnailJson(thumbnailRequest)
        val thumbnailResult = JSONObject(thumbnailResultJson)
        require(thumbnailResult.optString("status") == "completed") {
            "Native video thumbnail extraction failed: $thumbnailResultJson"
        }

        return JSONObject()
            .put("engine", "android-native-light-compressor")
            .put("output_video_path", finalVideoPath)
            .put("output_cover_path", thumbnailResult.optString("output_path", outputCoverPath))
            .put("video_mime_type", "video/mp4")
            .put(
                "cover_mime_type",
                thumbnailResult.optString(
                    "mime_type",
                    AndroidPlatformMediaProcessorOptions.coverMimeType(coverOptions),
                ),
            )
            .put("video_result_json", compressionResult.toString())
            .put("cover_result_json", thumbnailResult.toString())
            .put(
                "result_json",
                JSONObject()
                    .put("engine", "android-native-light-compressor")
                    .put("compression", compressionResult)
                    .put("thumbnail", thumbnailResult)
                    .toString(),
            )
            .toString()
    }

    private fun JSONObject.requireString(name: String): String =
        optString(name).takeIf { it.isNotBlank() }
            ?: throw IllegalArgumentException("Missing required field: $name")
}

object AndroidPlatformMediaProcessorOptions {
    fun compressionOptions(options: JSONObject): JSONObject {
        val value = JSONObject()
        options.optString("resolution_preset")
            .takeIf { it.isNotBlank() }
            ?.let { value.put("resolution_preset", it) }
        options.optString("quality")
            .takeIf { it.isNotBlank() }
            ?.let { value.put("quality", it) }
        val bitrate = options.optLong("target_bitrate", 0)
        if (bitrate > 0) {
            val remainder = if (bitrate % 1_000_000L == 0L) 0L else 1L
            value.put("video_bitrate", bitrate / 1_000_000L + remainder)
        }
        value.put("disable_audio", options.optBoolean("disable_audio", false))
        value.put("output_container", options.optString("container", "mp4"))
        value.put("is_min_bitrate_check_enabled", options.optBoolean("keep_original_when_smaller", true))
        return value
    }

    fun coverOptions(options: JSONObject): JSONObject =
        JSONObject()
            .put("time_ms", optionLong(options, "cover_time_ms", "time_ms", 0L))
            .put("quality", optionInt(options, "cover_quality", "quality", 80).coerceIn(1, 100))
            .put("format", coverFormat(options))

    fun coverMimeType(options: JSONObject): String =
        if (coverFormat(options) == "png") "image/png" else "image/jpeg"

    fun coverFormat(options: JSONObject): String {
        val raw = options.optString("cover_format", options.optString("format", "jpg"))
        return if (raw.equals("png", ignoreCase = true)) "png" else "jpg"
    }

    private fun optionLong(
        options: JSONObject,
        primary: String,
        fallback: String,
        defaultValue: Long,
    ): Long =
        when {
            options.has(primary) -> options.optLong(primary, defaultValue)
            options.has(fallback) -> options.optLong(fallback, defaultValue)
            else -> defaultValue
        }

    private fun optionInt(
        options: JSONObject,
        primary: String,
        fallback: String,
        defaultValue: Int,
    ): Int =
        when {
            options.has(primary) -> options.optInt(primary, defaultValue)
            options.has(fallback) -> options.optInt(fallback, defaultValue)
            else -> defaultValue
        }
}
