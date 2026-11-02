package co.mp.sdk.media.nativecompressor

import org.json.JSONObject

enum class NativeVideoThumbnailFormat(val jsonValue: String) {
    JPG("jpg"),
    PNG("png");

    val mimeType: String
        get() = when (this) {
            JPG -> "image/jpeg"
            PNG -> "image/png"
        }

    val fileExtension: String
        get() = when (this) {
            JPG -> "jpg"
            PNG -> "png"
        }

    companion object {
        fun parse(value: String?): NativeVideoThumbnailFormat =
            when (value?.lowercase()?.takeIf { it.isNotBlank() } ?: "jpg") {
                "jpg", "jpeg" -> JPG
                "png" -> PNG
                else -> throw IllegalArgumentException("unsupported thumbnail format: $value")
            }
    }
}

data class NativeVideoThumbnailOptions(
    val format: NativeVideoThumbnailFormat = NativeVideoThumbnailFormat.JPG,
    val quality: Int = 80,
    val timeMs: Long = 0,
) {
    val clampedQuality: Int = quality.coerceIn(1, 100)
}

data class NativeVideoThumbnailRequest(
    val input: NativeVideoCompressionInput,
    val output: NativeVideoCompressionOutput,
    val options: NativeVideoThumbnailOptions,
) {
    companion object {
        fun parse(json: String): NativeVideoThumbnailRequest {
            val root = JSONObject(json)
            val input = root.getJSONObject("input")
            val output = root.getJSONObject("output")
            val options = root.optJSONObject("options") ?: JSONObject()
            return NativeVideoThumbnailRequest(
                input = NativeVideoCompressionInput(
                    kind = input.getString("kind"),
                    localPath = input.optString("local_path").ifBlank { null },
                    uri = input.optString("uri").ifBlank { null },
                ),
                output = NativeVideoCompressionOutput(
                    kind = output.getString("kind"),
                    localPath = output.optString("local_path").ifBlank { null },
                    fileName = output.optString("file_name").ifBlank { null },
                ),
                options = NativeVideoThumbnailOptions(
                    format = NativeVideoThumbnailFormat.parse(
                        options.optionalString("format") ?: options.optionalString("cover_format"),
                    ),
                    quality = options.optionalInt("quality")
                        ?: options.optionalInt("cover_quality")
                        ?: 80,
                    timeMs = options.optionalLong("time_ms")
                        ?: options.optionalLong("cover_time_ms")
                        ?: 0L,
                ),
            )
        }
    }
}

data class NativeVideoThumbnailResult(
    val engine: String = "native-thumbnail",
    val platform: String = "android",
    val status: NativeVideoCompressionStatus,
    val inputPath: String? = null,
    val outputPath: String? = null,
    val outputSize: Long? = null,
    val width: Int? = null,
    val height: Int? = null,
    val mimeType: String? = null,
    val format: NativeVideoThumbnailFormat? = null,
    val quality: Int? = null,
    val timeMs: Long? = null,
    val errorCode: String? = null,
    val message: String? = null,
) {
    fun toJson(): String {
        val value = JSONObject()
            .put("engine", engine)
            .put("platform", platform)
            .put("status", status.jsonValue)
        value.putOptional("input_path", inputPath)
        value.putOptional("output_path", outputPath)
        value.putOptional("output_size", outputSize)
        value.putOptional("width", width)
        value.putOptional("height", height)
        value.putOptional("mime_type", mimeType)
        value.putOptional("format", format?.jsonValue)
        value.putOptional("quality", quality)
        value.putOptional("time_ms", timeMs)
        value.putOptional("error_code", errorCode)
        value.putOptional("message", message)
        return value.toString()
    }
}

internal fun JSONObject.optionalLong(name: String): Long? =
    if (has(name) && !isNull(name)) getLong(name) else null
