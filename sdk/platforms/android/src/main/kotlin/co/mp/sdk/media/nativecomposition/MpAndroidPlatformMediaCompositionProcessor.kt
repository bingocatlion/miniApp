package co.mp.sdk.media.nativecomposition

import android.content.Context
import co.mp.sdk.PlatformMediaCompositionProcessor
import co.mp.sdk.MpAndroidFileResourceFacade
import co.mp.sdk.media.nativecompressor.AndroidPlatformMediaProcessorOptions
import co.mp.sdk.media.nativecompressor.MpNativeVideoCompressionHandle
import co.mp.sdk.media.nativecompressor.MpNativeVideoCompressor
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

class MpAndroidPlatformMediaCompositionProcessor(
    context: Context,
    private val timeoutSeconds: Long = 180,
) : PlatformMediaCompositionProcessor {
    private val appContext: Context = context.applicationContext ?: context
    private val activeTasks = ConcurrentHashMap<String, MpNativeVideoCompressionHandle>()

    override fun cancelCompositionTask(taskId: String): Boolean =
        activeTasks.remove(taskId)?.let {
            it.cancel()
            true
        } ?: false

    override fun probeCompositionCapabilitiesJson(): String =
        JSONObject()
            .put("engine", "android-native-light-compressor-composition")
            .put("status", "available")
            .put("composition_schema_version", 1)
            .put("tracks", JSONArray(listOf("video")))
            .put("single_video_export", true)
            .put("orientation_policy", "bake")
            .put("unsupported_tracks", JSONArray(listOf("image", "tgs", "webm", "audio")))
            .toString()

    override fun composeMediaJson(requestJson: String): String {
        val requestEnvelope = JSONObject(requestJson)
        val taskId = requestEnvelope.optString("task_id", "platform-composition:${UUID.randomUUID()}")
        val outputPath = requestEnvelope.requireString("output_local_path")
        val composition = JSONObject(requestEnvelope.requireString("request_json"))
        val sourcePath = singleVideoSourcePath(composition)
        val output = composition.optJSONObject("output") ?: JSONObject()

        val compressionRequest = MpAndroidFileResourceFacade.createNativeVideoCompressionRequestJson(
            inputPath = sourcePath,
            outputPath = outputPath,
            compressionOptionsJson = AndroidPlatformMediaProcessorOptions.compressionOptions(output).toString(),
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
            require(latch.await(timeoutSeconds, TimeUnit.SECONDS)) {
                "Native media composition timed out after ${timeoutSeconds}s"
            }
        } finally {
            activeTasks.remove(taskId)
        }
        val compressionResult = JSONObject(compressionResultJson)
        require(compressionResult.optString("status") == "completed") {
            "Native media composition failed: $compressionResultJson"
        }
        val finalOutputPath = compressionResult.optString("output_path", outputPath)
        return JSONObject()
            .put("engine", "android-native-light-compressor-composition")
            .put("output_local_path", finalOutputPath)
            .put("mime_type", "video/mp4")
            .put(
                "result_json",
                JSONObject()
                    .put("engine", "android-native-light-compressor-composition")
                    .put("source_path", sourcePath)
                    .put("orientation_policy", "bake")
                    .put("compression", compressionResult)
                    .toString(),
            )
            .toString()
    }

    private fun singleVideoSourcePath(composition: JSONObject): String {
        val tracks = composition
            .optJSONObject("timeline")
            ?.optJSONArray("tracks")
            ?: throw IllegalArgumentException("InvalidTimeline: timeline.tracks is required")
        require(tracks.length() == 1) {
            "UnsupportedMediaCompositionEngine: Android native first stage supports single video track only"
        }
        val track = tracks.optJSONObject(0)
            ?: throw IllegalArgumentException("InvalidTimeline: timeline.tracks[0] must be an object")
        require(track.optString("kind") == "video") {
            "UnsupportedMediaCompositionEngine: Android native first stage supports video track only"
        }
        return track
            .optJSONObject("source")
            ?.requireString("local_path")
            ?: throw IllegalArgumentException("InvalidTimeline: source.local_path is required")
    }

    private fun JSONObject.requireString(name: String): String =
        optString(name).takeIf { it.isNotBlank() }
            ?: throw IllegalArgumentException("Missing required field: $name")
}
