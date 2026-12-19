package co.mp.sdk.media.nativecomposition

import android.content.Context
import android.media.MediaFormat
import android.util.Log
import androidx.annotation.OptIn
import androidx.media3.common.util.UnstableApi
import androidx.media3.transformer.ExportException
import co.mp.sdk.PlatformMediaCompositionProcessor
import co.mp.sdk.MpAndroidFileResourceFacade
import co.mp.sdk.media.nativecompressor.AndroidPlatformMediaProcessorOptions
import co.mp.sdk.media.nativecompressor.AndroidVideoExport
import co.mp.sdk.media.nativecompressor.MpNativeVideoCompressor
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

class MpAndroidPlatformMediaCompositionProcessor @JvmOverloads constructor(
    context: Context,
    private val timeoutSeconds: Long = 180,
) : PlatformMediaCompositionProcessor {
    private val appContext: Context = context.applicationContext ?: context
    private val activeTasks = ConcurrentHashMap<String, () -> Unit>()

    override fun cancelCompositionTask(taskId: String): Boolean =
        activeTasks.remove(taskId)?.let {
            it()
            true
        } ?: false

    /** Reports the legacy resource exporter and the application timeline renderer. */
    override fun probeCompositionCapabilitiesJson(): String =
        JSONObject()
            .put("engine", "android-native-light-compressor-composition")
            .put("status", "available")
            .put("composition_schema_version", 1)
            .put("tracks", JSONArray(listOf("video")))
            .put("single_video_export", true)
            .put("orientation_policy", "bake")
            .put("unsupported_tracks", JSONArray(listOf("image", "tgs", "webm", "audio")))
            .put(
                "app_session",
                JSONObject().put("engine", "android-media3-composition")
                    .put("tracks", JSONArray(listOf("video", "audio", "image", "tgs", "webm")))
                    .put("webm_frame_source", "sdk_png_v1")
                    .put("image_keyframe_interpolation", JSONArray(listOf("linear", "hold"))),
            )
            .toString()

    override fun composeMediaJson(requestJson: String): String {
        val requestEnvelope = JSONObject(requestJson)
        val taskId = requestEnvelope.optString("task_id", "platform-composition:${UUID.randomUUID()}")
        val outputPath = requestEnvelope.requireString("output_local_path")
        val composition = JSONObject(requestEnvelope.requireString("request_json"))
        if (composition.optJSONObject("options")?.optBoolean("app_session") == true) {
            return composeApplicationVideo(taskId, composition, File(outputPath))
        }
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
        val cancel = handle::cancel
        activeTasks[taskId] = cancel
        try {
            require(latch.await(timeoutSeconds, TimeUnit.SECONDS)) {
                "Native media composition timed out after ${timeoutSeconds}s"
            }
        } finally {
            activeTasks.remove(taskId, cancel)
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

    /** Publishes a verified export from a private draft after the Media3 worker releases it. */
    @OptIn(UnstableApi::class)
    private fun composeApplicationVideo(taskId: String, request: JSONObject, output: File): String {
        val draft = File(output.parentFile, ".mp-compose-${UUID.randomUUID()}.mp4")
        val audioScratch = File(output.parentFile, "${draft.nameWithoutExtension}-audio")
        try {
            val plan = AndroidAppVideoComposition(request, audioScratch)
            if (output.exists()) throw IOException("Native composition output already exists")
            Log.d(TAG, "Starting application video composition (encode audio: ${plan.encodeAudio})")
            val exporter = AndroidVideoExport(appContext)
            val cancel = exporter::cancel
            try {
                exporter.use {
                    check(activeTasks.putIfAbsent(taskId, cancel) == null) { "Android composition already active" }
                    exporter.export(
                        plan.composition, draft, MediaFormat.MIMETYPE_VIDEO_AVC, plan.encodeAudio, timeoutSeconds,
                        videoDurationMs = plan.durationMs, alignAudio = plan.alignAudio, fps = plan.fps,
                    )
                }
            } finally {
                activeTasks.remove(taskId, cancel)
            }
            plan.verify(draft)
            val receipt = JSONObject().put("engine", "android-media3-composition")
                .put("output_local_path", output.absolutePath).put("mime_type", "video/mp4").toString()
            if (output.exists() || !draft.renameTo(output)) throw IOException("Native composition could not publish")
            Log.d(TAG, "Verified and published application video composition")
            return receipt
        } catch (error: ExportException) {
            Log.d(TAG, "Composition encoder error ${error.errorCode}")
            throw AndroidAppVideoComposition.unsupported()
        } catch (_: JSONException) {
            throw AndroidAppVideoComposition.unsupported()
        } catch (_: IllegalArgumentException) {
            throw AndroidAppVideoComposition.unsupported()
        } catch (_: UnsupportedOperationException) {
            throw AndroidAppVideoComposition.unsupported()
        } finally {
            if (draft.exists() && !draft.delete()) Log.d(TAG, "Composition draft remains for SDK sandbox cleanup")
            if (audioScratch.exists() && !audioScratch.deleteRecursively()) {
                Log.d(TAG, "Composition audio remains for SDK sandbox cleanup")
            }
        }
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

    private companion object {
        const val TAG = "MpAndroidComposition"
    }
}
