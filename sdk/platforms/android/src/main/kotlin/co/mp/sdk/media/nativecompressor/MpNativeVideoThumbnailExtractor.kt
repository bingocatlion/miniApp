package co.mp.sdk.media.nativecompressor

import android.content.Context
import android.graphics.Bitmap
import android.media.MediaMetadataRetriever
import android.net.Uri
import java.io.File

class MpNativeVideoThumbnailExtractor(
    context: Context,
) {
    private val appContext: Context = context.applicationContext

    fun extractThumbnailJson(requestJson: String): String {
        val request = NativeVideoThumbnailRequest.parse(requestJson)
        val input = resolveInput(request)
            ?: return failed("input_not_found", "Input video does not exist").toJson()
        val output = resolveOutput(request)
            ?: return failed("invalid_request", "Android native thumbnail extraction requires a writable output").toJson()

        output.parentFile?.mkdirs()
        output.delete()
        return try {
            val retriever = MediaMetadataRetriever()
            try {
                retriever.setDataSource(appContext, Uri.fromFile(input.file))
                val frame = retriever.getFrameAtTime(
                    request.options.timeMs * 1_000,
                    MediaMetadataRetriever.OPTION_CLOSEST_SYNC,
                ) ?: return failed("frame_unavailable", "Unable to extract video frame").toJson()
                frame.use { bitmap ->
                    output.outputStream().use { stream ->
                        val compressFormat = when (request.options.format) {
                            NativeVideoThumbnailFormat.JPG -> Bitmap.CompressFormat.JPEG
                            NativeVideoThumbnailFormat.PNG -> Bitmap.CompressFormat.PNG
                        }
                        if (!bitmap.compress(compressFormat, request.options.clampedQuality, stream)) {
                            return failed("encode_failed", "Unable to encode thumbnail").toJson()
                        }
                    }
                    NativeVideoThumbnailResult(
                        status = NativeVideoCompressionStatus.COMPLETED,
                        inputPath = input.file.absolutePath,
                        outputPath = output.absolutePath,
                        outputSize = output.length(),
                        width = bitmap.width,
                        height = bitmap.height,
                        mimeType = request.options.format.mimeType,
                        format = request.options.format,
                        quality = request.options.clampedQuality,
                        timeMs = request.options.timeMs,
                    ).toJson()
                }
            } finally {
                retriever.release()
            }
        } catch (error: Throwable) {
            output.delete()
            failed("internal_error", error.message ?: error::class.java.name).toJson()
        } finally {
            if (input.temporary) {
                runCatching { input.file.delete() }
            }
        }
    }

    private data class ResolvedInput(
        val file: File,
        val temporary: Boolean,
    )

    private fun resolveInput(request: NativeVideoThumbnailRequest): ResolvedInput? =
        when (request.input.kind) {
            "local_file" -> request.input.localPath
                ?.let(::File)
                ?.takeIf { it.isFile }
                ?.let { ResolvedInput(it, temporary = false) }
            "content_uri" -> request.input.uri
                ?.let(Uri::parse)
                ?.let { uri ->
                    val temp = File.createTempFile("mp-native-thumbnail-input-", ".video", appContext.cacheDir)
                    try {
                        appContext.contentResolver.openInputStream(uri)?.use { input ->
                            temp.outputStream().use { output -> input.copyTo(output) }
                        } ?: return null
                        ResolvedInput(temp, temporary = true)
                    } catch (error: Throwable) {
                        temp.delete()
                        throw error
                    }
                }
            else -> null
        }

    private fun resolveOutput(request: NativeVideoThumbnailRequest): File? =
        when (request.output.kind) {
            "local_file" -> request.output.localPath?.let(::File)
            "app_cache" -> request.output.fileName
                ?.takeIf { it.isNotBlank() }
                ?.let { File(appContext.cacheDir, it) }
            else -> null
        }

    private fun failed(code: String, message: String): NativeVideoThumbnailResult =
        NativeVideoThumbnailResult(
            status = NativeVideoCompressionStatus.FAILED,
            errorCode = code,
            message = message,
        )
}

private inline fun <T> Bitmap.use(block: (Bitmap) -> T): T =
    try {
        block(this)
    } finally {
        recycle()
    }
