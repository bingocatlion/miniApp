package co.mp.sdk

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import co.mp.sdk.media.nativecompressor.MpAndroidPlatformMediaProcessor
import co.mp.sdk.media.nativecompressor.MpNativeVideoCompressor
import co.mp.sdk.media.nativecompressor.MpNativeVideoThumbnailExtractor
import co.mp.sdk.media.nativecomposition.MpAndroidPlatformMediaCompositionProcessor
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

class MpAndroidFileResourceFacade private constructor(
    context: Context,
    private val fileManager: FileManager,
) {
    private val appContext: Context = context.applicationContext ?: context

    /** Registers the Android processor for video upload preparation. */
    suspend fun registerPlatformMediaProcessor(timeoutSeconds: Long = 180) {
        fileManager.setPlatformMediaProcessor(
            MpAndroidPlatformMediaProcessor(appContext, timeoutSeconds),
        )
    }

    /** Registers the Android processor for media composition. */
    suspend fun registerPlatformMediaCompositionProcessor(timeoutSeconds: Long = 180) {
        fileManager.setPlatformMediaCompositionProcessor(
            MpAndroidPlatformMediaCompositionProcessor(appContext, timeoutSeconds),
        )
    }

    suspend fun prepareLocalFileFromUriJson(
        uri: Uri,
        filename: String? = null,
        mimeType: String? = null,
    ): String = withContext(Dispatchers.IO) {
        val resolvedName = filename?.takeIf { it.isNotBlank() } ?: displayName(uri)
        val resolvedMime = mimeType?.takeIf { it.isNotBlank() }
            ?: appContext.contentResolver.getType(uri)
        val bytes = appContext.contentResolver.openInputStream(uri)?.use { input ->
            input.readBytes()
        } ?: throw IllegalArgumentException("Unable to open uri: $uri")

        fileManager.prepareLocalFileFromBytesJson(
            fileData = bytes,
            filename = resolvedName,
            mimeType = resolvedMime,
        )
    }

    suspend fun prepareAndUploadFileFromUriJson(
        uri: Uri,
        filename: String? = null,
        mimeType: String? = null,
        uploadOptionsJson: String? = null,
        progressListener: ProgressListener? = null,
    ): String = withContext(Dispatchers.IO) {
        val resolvedName = filename?.takeIf { it.isNotBlank() } ?: displayName(uri)
        val resolvedMime = mimeType?.takeIf { it.isNotBlank() }
            ?: appContext.contentResolver.getType(uri)
        val bytes = appContext.contentResolver.openInputStream(uri)?.use { input ->
            input.readBytes()
        } ?: throw IllegalArgumentException("Unable to open uri: $uri")

        fileManager.prepareAndUploadFileFromBytesJson(
            fileData = bytes,
            filename = resolvedName,
            mimeType = resolvedMime,
            uploadOptionsJson = uploadOptionsJson,
            progressListener = progressListener,
        )
    }

    suspend fun prepareAndUploadVideoWithCoverJson(
        videoUri: Uri,
        coverUri: Uri,
        optionsJson: String? = null,
        progressListener: ProgressListener? = null,
    ): String {
        val video = prepareLocalFileFromUriJson(videoUri)
        val cover = prepareLocalFileFromUriJson(coverUri)
        val videoLocalFileId = requireFileId(video, "video")
        val coverLocalFileId = requireFileId(cover, "cover")
        return fileManager.prepareAndUploadVideoWithCoverJson(
            videoLocalFileId = videoLocalFileId,
            coverLocalFileId = coverLocalFileId,
            optionsJson = optionsJson,
            progressListener = progressListener,
        )
    }

    suspend fun prepareAndUploadNativeCompressedVideoWithCoverJson(
        videoUri: Uri,
        coverUri: Uri,
        compressionOptionsJson: String? = null,
        uploadOptionsJson: String? = null,
        progressListener: ProgressListener? = null,
        timeoutSeconds: Long = 180,
    ): String {
        val output = compressNativeVideoToTemp(
            videoUri = videoUri,
            compressionOptionsJson = compressionOptionsJson,
            progressListener = progressListener,
            timeoutSeconds = timeoutSeconds,
        )
        return try {
            val compressed = fileManager.prepareLocalFileFromPathJson(
                localPath = output.absolutePath,
                mimeType = "video/mp4",
            )
            val cover = prepareLocalFileFromUriJson(coverUri)
            val videoLocalFileId = requireFileId(compressed, "native compressed video")
            val coverLocalFileId = requireFileId(cover, "cover")
            fileManager.prepareAndUploadVideoWithCoverJson(
                videoLocalFileId = videoLocalFileId,
                coverLocalFileId = coverLocalFileId,
                optionsJson = uploadOptionsWithoutRustTranscode(uploadOptionsJson),
                progressListener = progressListener,
            )
        } finally {
            output.delete()
        }
    }

    suspend fun prepareAndUploadNativeCompressedVideoJson(
        videoUri: Uri,
        compressionOptionsJson: String? = null,
        thumbnailOptionsJson: String? = null,
        uploadOptionsJson: String? = null,
        progressListener: ProgressListener? = null,
        timeoutSeconds: Long = 180,
    ): String {
        val output = compressNativeVideoToTemp(
            videoUri = videoUri,
            compressionOptionsJson = compressionOptionsJson,
            progressListener = progressListener,
            timeoutSeconds = timeoutSeconds,
        )
        val coverOutput = File(
            appContext.cacheDir,
            "mp-native-cover-${UUID.randomUUID()}.${thumbnailExtension(thumbnailOptionsJson)}",
        )
        return try {
            progressListener?.onStageChanged(
                "native_video_thumbnail",
                "Extracting video cover with Android native media stack",
            )
            val thumbnailJson = createNativeVideoThumbnailRequestJson(
                inputPath = output.absolutePath,
                outputPath = coverOutput.absolutePath,
                thumbnailOptionsJson = thumbnailOptionsJson,
            )
            val thumbnailResultJson =
                MpNativeVideoThumbnailExtractor(appContext).extractThumbnailJson(thumbnailJson)
            val thumbnailResult = JSONObject(thumbnailResultJson)
            require(thumbnailResult.optString("status") == "completed") {
                "Native video thumbnail extraction failed: $thumbnailResultJson"
            }
            val compressed = fileManager.prepareLocalFileFromPathJson(
                localPath = output.absolutePath,
                mimeType = "video/mp4",
            )
            val cover = fileManager.prepareLocalFileFromPathJson(
                localPath = thumbnailResult.optString("output_path", coverOutput.absolutePath),
                mimeType = thumbnailResult.optString("mime_type", thumbnailMimeType(thumbnailOptionsJson)),
            )
            val videoLocalFileId = requireFileId(compressed, "native compressed video")
            val coverLocalFileId = requireFileId(cover, "native extracted cover")
            fileManager.prepareAndUploadVideoWithCoverJson(
                videoLocalFileId = videoLocalFileId,
                coverLocalFileId = coverLocalFileId,
                optionsJson = uploadOptionsWithoutRustTranscode(uploadOptionsJson),
                progressListener = progressListener,
            )
        } finally {
            output.delete()
            coverOutput.delete()
        }
    }

    suspend fun getOrPrepareFileJson(
        fileId: String,
        optionsJson: String? = null,
        progressListener: ProgressListener? = null,
    ): String = fileManager.getOrPrepareFileJson(fileId, optionsJson, progressListener)

    suspend fun getOrPrepareMediaJson(
        fileId: String,
        optionsJson: String? = null,
        progressListener: ProgressListener? = null,
    ): String = fileManager.getOrPrepareMediaJson(fileId, optionsJson, progressListener)

    suspend fun releaseUsableFile(handleId: String) = fileManager.releaseUsableFile(handleId)

    private fun displayName(uri: Uri): String {
        if (uri.scheme == "file") {
            return File(uri.path.orEmpty()).name.takeIf { it.isNotBlank() } ?: "mp-file"
        }
        appContext.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val index = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (index >= 0) {
                        val name = cursor.getString(index)
                        if (!name.isNullOrBlank()) {
                            return name
                        }
                    }
                }
            }
        return "mp-file"
    }

    private fun copyUriToTempFile(uri: Uri, prefix: String, suffix: String): File {
        val temp = File.createTempFile(prefix, suffix, appContext.cacheDir)
        return try {
            appContext.contentResolver.openInputStream(uri)?.use { input ->
                temp.outputStream().use { output ->
                    input.copyTo(output)
                }
            } ?: throw IllegalArgumentException("Unable to open uri: $uri")
            temp
        } catch (error: Throwable) {
            temp.delete()
            throw error
        }
    }

    private fun compressNativeVideoToTemp(
        videoUri: Uri,
        compressionOptionsJson: String?,
        progressListener: ProgressListener?,
        timeoutSeconds: Long,
    ): File {
        val input = copyUriToTempFile(videoUri, "mp-native-video-input-", ".mp4")
        val output = File(appContext.cacheDir, "mp-native-video-${UUID.randomUUID()}.mp4")
        return try {
            val requestJson = createNativeVideoCompressionRequestJson(
                inputPath = input.absolutePath,
                outputPath = output.absolutePath,
                compressionOptionsJson = compressionOptionsJson,
            )
            val latch = CountDownLatch(1)
            var resultJson = "{}"
            progressListener?.onStageChanged(
                "native_video_compression",
                "Compressing video with Android LightCompressor",
            )
            MpNativeVideoCompressor(appContext).startCompressionJson(
                requestJson = requestJson,
                onProgress = { progressJson ->
                    forwardNativeCompressionProgress(progressJson, progressListener)
                },
                completion = {
                    resultJson = it
                    latch.countDown()
                },
            )
            require(latch.await(timeoutSeconds, TimeUnit.SECONDS)) {
                "Native video compression timed out after ${timeoutSeconds}s"
            }
            val result = JSONObject(resultJson)
            require(result.optString("status") == "completed") {
                "Native video compression failed: $resultJson"
            }
            val outputPath = result.optString("output_path", output.absolutePath)
            if (outputPath != output.absolutePath) {
                val actual = File(outputPath)
                require(actual.isFile) { "Native video compression output missing: $outputPath" }
                actual.copyTo(output, overwrite = true)
            }
            output
        } catch (error: Throwable) {
            output.delete()
            throw error
        } finally {
            input.delete()
        }
    }

    private fun requireFileId(handleJson: String, label: String): String {
        val marker = "\"file_id\":\""
        val start = handleJson.indexOf(marker)
        require(start >= 0) { "Missing $label file_id in prepared handle JSON" }
        val valueStart = start + marker.length
        val valueEnd = handleJson.indexOf('"', valueStart)
        require(valueEnd > valueStart) { "Invalid $label file_id in prepared handle JSON" }
        return handleJson.substring(valueStart, valueEnd)
    }

    companion object {
        private const val NATIVE_PROGRESS_TOTAL = 100UL

        /** Creates a facade after its native media processors are registered. */
        suspend fun create(context: Context, fileManager: FileManager): MpAndroidFileResourceFacade {
            val facade = MpAndroidFileResourceFacade(context, fileManager)
            facade.registerPlatformMediaProcessor()
            facade.registerPlatformMediaCompositionProcessor()
            return facade
        }

        internal fun forwardNativeCompressionProgress(
            progressJson: String,
            progressListener: ProgressListener?,
        ) {
            if (progressListener == null) {
                return
            }
            val value = runCatching { JSONObject(progressJson) }.getOrNull() ?: return
            val progress = value.optDouble("progress", 0.0)
                .coerceIn(0.0, 100.0)
                .toLong()
                .toULong()
            progressListener.onProgress(progress, NATIVE_PROGRESS_TOTAL)
            when (value.optString("status")) {
                "cancelled" -> progressListener.onCancelled()
                "failed" -> progressListener.onError(
                    value.optString("message", "Android native video compression failed"),
                )
            }
        }

        @JvmStatic
        fun createNativeVideoCompressionRequestJson(
            inputPath: String,
            outputPath: String,
            compressionOptionsJson: String? = null,
        ): String {
            val options = compressionOptionsJson
                ?.takeIf { it.isNotBlank() }
                ?.let(::JSONObject)
                ?: JSONObject()
            if (!options.has("quality")) {
                options.put("quality", "medium")
            }
            if (!options.has("is_min_bitrate_check_enabled")) {
                options.put("is_min_bitrate_check_enabled", true)
            }
            if (!options.has("disable_audio")) {
                options.put("disable_audio", false)
            }
            if (!options.has("output_container")) {
                options.put("output_container", "mp4")
            }
            return JSONObject()
                .put(
                    "input",
                    JSONObject()
                        .put("kind", "local_file")
                        .put("local_path", inputPath),
                )
                .put(
                    "output",
                    JSONObject()
                        .put("kind", "local_file")
                        .put("local_path", outputPath),
                )
                .put("options", options)
                .toString()
        }

        @JvmStatic
        fun createNativeVideoThumbnailRequestJson(
            inputPath: String,
            outputPath: String,
            thumbnailOptionsJson: String? = null,
        ): String {
            val options = thumbnailOptionsJson
                ?.takeIf { it.isNotBlank() }
                ?.let(::JSONObject)
                ?: JSONObject()
            if (!options.has("format") && !options.has("cover_format")) {
                options.put("format", "jpg")
            }
            if (!options.has("quality") && !options.has("cover_quality")) {
                options.put("quality", 80)
            }
            if (!options.has("time_ms") && !options.has("cover_time_ms")) {
                options.put("time_ms", 0L)
            }
            return JSONObject()
                .put(
                    "input",
                    JSONObject()
                        .put("kind", "local_file")
                        .put("local_path", inputPath),
                )
                .put(
                    "output",
                    JSONObject()
                        .put("kind", "local_file")
                        .put("local_path", outputPath),
                )
                .put("options", options)
                .toString()
        }

        @JvmStatic
        fun uploadOptionsWithoutRustTranscode(optionsJson: String?): String? {
            val raw = optionsJson?.takeIf { it.isNotBlank() } ?: return null
            val value = JSONObject(raw)
            value.remove("transcode")
            return value.toString()
        }

        @JvmStatic
        fun thumbnailExtension(thumbnailOptionsJson: String?): String {
            val format = thumbnailFormat(thumbnailOptionsJson)
            return if (format == "png") "png" else "jpg"
        }

        @JvmStatic
        fun thumbnailMimeType(thumbnailOptionsJson: String?): String {
            val format = thumbnailFormat(thumbnailOptionsJson)
            return if (format == "png") "image/png" else "image/jpeg"
        }

        private fun thumbnailFormat(thumbnailOptionsJson: String?): String {
            val options = thumbnailOptionsJson
                ?.takeIf { it.isNotBlank() }
                ?.let(::JSONObject)
                ?: JSONObject()
            return options.optString(
                "format",
                options.optString("cover_format", "jpg"),
            ).lowercase()
        }
    }
}
