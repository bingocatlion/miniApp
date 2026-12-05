package co.mp.sdk.media.nativecompressor

import android.content.Context
import android.media.MediaCodecList
import android.media.MediaExtractor
import android.media.MediaFormat
import android.os.Build
import android.util.Log
import androidx.media3.transformer.ExportException
import co.mp.sdk.PlatformRequestFailure
import co.mp.sdk.PlatformMediaProcessor
import co.mp.sdk.MpAndroidFileResourceFacade
import co.mp.sdk.SdkException
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

class MpAndroidPlatformMediaProcessor @JvmOverloads constructor(
    context: Context,
    private val timeoutSeconds: Long = 180,
) : PlatformMediaProcessor {
    private val appContext: Context = context.applicationContext ?: context
    private val activeTasks = ConcurrentHashMap<String, () -> Unit>()

    override fun cancelMediaTask(taskId: String) {
        activeTasks[taskId]?.invoke()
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
        if (request.optString("operation") == "transcode") {
            return transcode(taskId, File(inputPath), File(outputVideoPath), outputCoverPath, transcodeOptions)
        }
        val coverOptions = request.optJSONObject("cover_options") ?: JSONObject()

        val compressionOptions = AndroidPlatformMediaProcessorOptions.compressionOptions(transcodeOptions)
        val compressionRequest = MpAndroidFileResourceFacade.createNativeVideoCompressionRequestJson(
            inputPath = inputPath,
            outputPath = outputVideoPath,
            compressionOptionsJson = compressionOptions.toString(),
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
            val completed = latch.await(timeoutSeconds, TimeUnit.SECONDS)
            if (!completed) handle.cancel()
            require(completed) {
                "Native video compression timed out after ${timeoutSeconds}s"
            }
        } finally {
            activeTasks.remove(taskId, cancel)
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

    /** Runs an explicit MP4 export and publishes a receipt only for verified output tracks. */
    private fun transcode(taskId: String, input: File, output: File, cover: String, options: JSONObject): String {
        val codec = options.optString("video_codec")
        val videoMime = when (codec) {
            "h264" -> MediaFormat.MIMETYPE_VIDEO_AVC
            "hevc" -> {
                if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N) throw unsupportedTranscode()
                MediaFormat.MIMETYPE_VIDEO_HEVC
            }
            else -> throw unsupportedTranscode()
        }
        if (options.optString("container") != "mp4" || options.optString("audio_codec") != "aac" ||
            !hasEncoder(videoMime)
        ) throw unsupportedTranscode()
        val source = readTracks(input.absolutePath)
        val encodeAudio = source.audio.any { it != MediaFormat.MIMETYPE_AUDIO_AAC }
        if (source.video.size != 1 || source.audio.size > 1 ||
            (encodeAudio && !hasEncoder(MediaFormat.MIMETYPE_AUDIO_AAC))
        ) throw unsupportedTranscode()
        check(!output.exists()) { "Android video transcode output already exists" }

        var ownsDraft = false
        var published = false
        try {
            Log.d(TAG, "Starting MP4 transcode to $videoMime (encode audio: $encodeAudio)")
            val export = AndroidVideoExport(appContext)
            val cancel = export::cancel
            try {
                export.use {
                    check(activeTasks.putIfAbsent(taskId, cancel) == null) { "Android video transcode already active" }
                    ownsDraft = true
                    export.transcode(input, output, videoMime, encodeAudio, timeoutSeconds)
                }
            } finally {
                activeTasks.remove(taskId, cancel)
            }
            return transcodeReceipt(output.absolutePath, cover, source, codec, videoMime).also {
                published = true
                Log.d(TAG, "Verified MP4 transcode tracks for $videoMime")
            }
        } catch (error: ExportException) {
            Log.d(TAG, "Android video export failed with code ${error.errorCode}")
            throw unsupportedTranscode()
        } catch (_: IllegalArgumentException) {
            throw unsupportedTranscode()
        } catch (_: UnsupportedOperationException) {
            throw unsupportedTranscode()
        } finally {
            if (ownsDraft && !published && output.exists() && !output.delete()) {
                Log.d(TAG, "Android transcode output remains for SDK sandbox cleanup")
            }
        }
    }

    /** Reports the extracted track formats from the actual encoder output. */
    private fun transcodeReceipt(output: String, cover: String, input: Tracks, codec: String, videoMime: String): String {
        val tracks = readTracks(output)
        if (tracks.video != listOf(videoMime) ||
            tracks.audio.size != input.audio.size ||
            tracks.audio.any { it != MediaFormat.MIMETYPE_AUDIO_AAC }
        ) throw unsupportedTranscode()
        return JSONObject()
            .put("engine", "android-media3-transcode")
            .put("output_video_path", output)
            .put("output_cover_path", cover)
            .put("video_mime_type", "video/mp4")
            .put("video_result_json", JSONObject()
                .put("video_codec", codec)
                .put("audio_codec", if (tracks.audio.isEmpty()) JSONObject.NULL else "aac")
                .toString())
            .toString()
    }

    /** Checks whether a regular Android encoder advertises the exact requested MIME type. */
    private fun hasEncoder(mimeType: String): Boolean =
        MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.any { codec ->
            codec.isEncoder && codec.supportedTypes.any { it.equals(mimeType, ignoreCase = true) }
        }

    private data class Tracks(val video: List<String>, val audio: List<String>)

    /** Reads stream descriptions without opening encoder resources. */
    private fun readTracks(path: String): Tracks {
        val extractor = MediaExtractor()
        try {
            extractor.setDataSource(path)
            val formats = (0 until extractor.trackCount).mapNotNull {
                extractor.getTrackFormat(it).getString(MediaFormat.KEY_MIME)
            }
            return Tracks(formats.filter { it.startsWith("video/") }, formats.filter { it.startsWith("audio/") })
        } catch (_: IOException) {
            throw unsupportedTranscode()
        } finally {
            extractor.release()
        }
    }

    /** Keeps codec capability failures stable across the Rust and Kotlin boundary. */
    private fun unsupportedTranscode(): SdkException = SdkException.FileOperationException(
        PlatformRequestFailure(9016, "sdk.media_unsupported", "Native codecs unavailable", null, false, null, "R0"),
    )

    private fun JSONObject.requireString(name: String): String =
        optString(name).takeIf { it.isNotBlank() }
            ?: throw IllegalArgumentException("Missing required field: $name")

    private companion object {
        const val TAG = "MpAndroidMediaProcessor"
    }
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
