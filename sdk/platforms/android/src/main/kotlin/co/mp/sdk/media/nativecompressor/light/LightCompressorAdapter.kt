package co.mp.sdk.media.nativecompressor.light

import android.content.Context
import android.media.MediaMetadataRetriever
import android.net.Uri
import co.mp.sdk.media.nativecompressor.NativeVideoCompressionQuality
import co.mp.sdk.media.nativecompressor.NativeVideoCompressionQualityPolicy
import co.mp.sdk.media.nativecompressor.NativeVideoCompressionRequest
import co.mp.sdk.media.nativecompressor.NativeVideoCompressionResult
import co.mp.sdk.media.nativecompressor.NativeVideoCompressionSkipDecision
import co.mp.sdk.media.nativecompressor.NativeVideoCompressionSkipReason
import co.mp.sdk.media.nativecompressor.NativeVideoCompressionStatus
import co.mp.sdk.media.nativecompressor.targetSize
import co.mp.sdk.media.nativecompressor.light.compressor.Compressor.compressVideo
import co.mp.sdk.media.nativecompressor.light.config.Configuration
import co.mp.sdk.media.nativecompressor.light.config.VideoResizer
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.io.File

class LightCompressorAdapter(
    context: Context,
) {
    private val appContext = context.applicationContext
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    fun start(
        taskId: String,
        request: NativeVideoCompressionRequest,
        token: NativeCompressionCancellationToken,
        onProgress: (String) -> Unit,
        completion: (String) -> Unit,
    ) {
        scope.launch {
            run(taskId, request, token, onProgress, completion)
        }
    }

    private suspend fun run(
        taskId: String,
        request: NativeVideoCompressionRequest,
        token: NativeCompressionCancellationToken,
        onProgress: (String) -> Unit,
        completion: (String) -> Unit,
    ) {
        val inputRef = resolveInput(request)
        if (inputRef == null || !inputRef.file.isFile) {
            completion(failed(taskId, "input_not_found", "Input video does not exist").toJson())
            return
        }

        val output = resolveOutput(request)
        if (output == null) {
            completion(failed(taskId, "invalid_request", "Android native compression requires a writable output").toJson())
            return
        }

        output.parentFile?.mkdirs()
        output.delete()

        val startedAt = System.currentTimeMillis()
        try {
            val inputMetadata = readOutputMetadata(inputRef.file)
            when (val decision = NativeVideoCompressionQualityPolicy.skipDecision(
                sourceBitrate = inputMetadata.bitrate,
                sourceWidth = inputMetadata.width,
                sourceHeight = inputMetadata.height,
                options = request.options,
            )) {
                NativeVideoCompressionSkipDecision.Encode -> Unit
                is NativeVideoCompressionSkipDecision.CopySource -> {
                    copySource(
                        taskId = taskId,
                        input = inputRef.file,
                        output = output,
                        request = request,
                        startedAt = startedAt,
                        reason = decision.reason,
                        completion = completion,
                    )
                    return
                }
            }

            onProgress(progressJson(taskId, 0.0, "running"))
            val result = compressVideo(
                index = 0,
                context = appContext,
                srcUri = Uri.fromFile(inputRef.file),
                destination = output.absolutePath,
                streamableFile = null,
                configuration = configurationFor(request, output),
                cancellationToken = token,
                listener = object : CompressionProgressListener {
                    override fun onProgressChanged(index: Int, percent: Float) {
                        onProgress(progressJson(taskId, percent.coerceIn(0f, 100f).toDouble(), "running"))
                    }

                    override fun onProgressCancelled(index: Int) {
                        onProgress(progressJson(taskId, 0.0, "cancelled"))
                    }
                },
            )

            if (token.isCancelled() || !result.success && result.failureMessage == CANCELLED_MESSAGE) {
                output.delete()
                completion(cancelled(taskId).toJson())
                return
            }

            if (!result.success) {
                output.delete()
                completion(
                    failed(
                        taskId,
                        "compression_failed",
                        result.failureMessage ?: "Android native compression failed",
                    ).toJson(),
                )
                return
            }

            val metadata = readOutputMetadata(output)
            onProgress(progressJson(taskId, 100.0, "completed"))
            completion(
                NativeVideoCompressionResult(
                    platform = "android",
                    status = NativeVideoCompressionStatus.COMPLETED,
                    taskId = taskId,
                    inputPath = inputRef.file.absolutePath,
                    outputPath = result.path ?: output.absolutePath,
                    outputSize = output.length(),
                    quality = request.options.quality,
                    durationMs = System.currentTimeMillis() - startedAt,
                    width = metadata.width,
                    height = metadata.height,
                    videoCodec = "h264",
                    audioCopied = !request.options.disableAudio,
                    sourceCopied = false,
                    skippedReencode = false,
                ).toJson(),
            )
        } catch (error: Throwable) {
            output.delete()
            completion(failed(taskId, "internal_error", error.message ?: error::class.java.name).toJson())
        } finally {
            if (inputRef.temporary) {
                runCatching { inputRef.file.delete() }
            }
        }
    }

    private data class ResolvedInput(
        val file: File,
        val temporary: Boolean,
    )

    private data class OutputMetadata(
        val width: Int?,
        val height: Int?,
        val bitrate: Int?,
        val hasAudio: Boolean,
    )

    private fun configurationFor(
        request: NativeVideoCompressionRequest,
        output: File,
    ): Configuration =
        Configuration(
            quality = request.options.quality.toLightCompressorQuality(),
            isMinBitrateCheckEnabled = request.options.isMinBitrateCheckEnabled,
            videoBitrateInMbps = request.options.videoBitrateMbps,
            disableAudio = request.options.disableAudio,
            resizer = request.options.toVideoResizer(),
            videoNames = listOf(output.name),
        )

    private fun NativeVideoCompressionQuality.toLightCompressorQuality(): VideoQuality =
        when (this) {
            NativeVideoCompressionQuality.VERY_HIGH -> VideoQuality.VERY_HIGH
            NativeVideoCompressionQuality.HIGH -> VideoQuality.HIGH
            NativeVideoCompressionQuality.MEDIUM -> VideoQuality.MEDIUM
            NativeVideoCompressionQuality.LOW -> VideoQuality.LOW
            NativeVideoCompressionQuality.VERY_LOW -> VideoQuality.VERY_LOW
        }

    private fun co.mp.sdk.media.nativecompressor.NativeVideoCompressionOptions.toVideoResizer(): VideoResizer? =
        when (val targetSize = targetSize()) {
            null -> if (keepOriginalResolution) null else VideoResizer.auto
            else -> VideoResizer.limitSize(targetSize.maxWidth.toDouble(), targetSize.maxHeight.toDouble())
        }

    private fun resolveInput(request: NativeVideoCompressionRequest): ResolvedInput? =
        when (request.input.kind) {
            "local_file" -> request.input.localPath?.let { ResolvedInput(File(it), temporary = false) }
            "content_uri" -> copyContentUriToCache(request.input.uri)
            else -> null
        }

    private fun copyContentUriToCache(uriValue: String?): ResolvedInput? {
        if (uriValue.isNullOrBlank()) {
            return null
        }
        val uri = Uri.parse(uriValue)
        val tempFile = File.createTempFile("mp-native-compressor-input-", ".mp4", appContext.cacheDir)
        return try {
            val opened = appContext.contentResolver.openInputStream(uri)
            if (opened == null) {
                tempFile.delete()
                return null
            }
            opened.use { input ->
                tempFile.outputStream().use { output ->
                    input.copyTo(output)
                }
            }
            ResolvedInput(tempFile, temporary = true)
        } catch (_: Throwable) {
            tempFile.delete()
            null
        }
    }

    private fun resolveOutput(request: NativeVideoCompressionRequest): File? =
        when (request.output.kind) {
            "local_file" -> request.output.localPath?.let(::File)
            "app_cache" -> File(appContext.cacheDir, request.output.fileName ?: "mp-native-compressed.mp4")
            else -> null
        }

    private fun readOutputMetadata(output: File): OutputMetadata {
        val retriever = MediaMetadataRetriever()
        return try {
            retriever.setDataSource(output.absolutePath)
            OutputMetadata(
                width = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH)?.toIntOrNull(),
                height = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT)?.toIntOrNull(),
                bitrate = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_BITRATE)?.toIntOrNull(),
                hasAudio = retriever.extractMetadata(MediaMetadataRetriever.METADATA_KEY_HAS_AUDIO) == "yes",
            )
        } catch (_: Throwable) {
            OutputMetadata(width = null, height = null, bitrate = null, hasAudio = false)
        } finally {
            runCatching { retriever.release() }
        }
    }

    private fun copySource(
        taskId: String,
        input: File,
        output: File,
        request: NativeVideoCompressionRequest,
        startedAt: Long,
        reason: NativeVideoCompressionSkipReason,
        completion: (String) -> Unit,
    ) {
        input.copyTo(output, overwrite = true)
        val metadata = readOutputMetadata(output)
        completion(
            NativeVideoCompressionResult(
                platform = "android",
                status = NativeVideoCompressionStatus.COMPLETED,
                taskId = taskId,
                inputPath = input.absolutePath,
                outputPath = output.absolutePath,
                outputSize = output.length(),
                quality = request.options.quality,
                durationMs = System.currentTimeMillis() - startedAt,
                width = metadata.width,
                height = metadata.height,
                videoCodec = null,
                audioCopied = metadata.hasAudio,
                sourceCopied = true,
                skippedReencode = true,
                skipReason = reason,
                message = "source quality is below selected target; copied source without re-encoding",
            ).toJson(),
        )
    }

    private fun progressJson(taskId: String, progress: Double, status: String): String =
        JSONObject()
            .put("engine", "native-light-compressor")
            .put("platform", "android")
            .put("task_id", taskId)
            .put("status", status)
            .put("progress", progress.coerceIn(0.0, 100.0))
            .put("algorithm", "lightcompressor-mediacodec-egl-mp4builder")
            .toString()

    private fun failed(taskId: String, code: String, message: String): NativeVideoCompressionResult =
        NativeVideoCompressionResult(
            platform = "android",
            status = NativeVideoCompressionStatus.FAILED,
            taskId = taskId,
            errorCode = code,
            message = message,
        )

    private fun cancelled(taskId: String): NativeVideoCompressionResult =
        NativeVideoCompressionResult(
            platform = "android",
            status = NativeVideoCompressionStatus.CANCELLED,
            taskId = taskId,
        )

    private companion object {
        const val CANCELLED_MESSAGE = "The compression has stopped!"
    }
}
