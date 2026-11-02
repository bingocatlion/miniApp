package co.mp.sdk.media.nativecompressor

import org.json.JSONObject

enum class NativeVideoCompressionQuality {
    VERY_HIGH,
    HIGH,
    MEDIUM,
    LOW,
    VERY_LOW;

    fun jsonValue(): String =
        when (this) {
            VERY_HIGH -> "very_high"
            HIGH -> "high"
            MEDIUM -> "medium"
            LOW -> "low"
            VERY_LOW -> "very_low"
        }

    companion object {
        fun parse(value: String?): NativeVideoCompressionQuality =
            when (value ?: "medium") {
                "very_high" -> VERY_HIGH
                "high" -> HIGH
                "medium" -> MEDIUM
                "low" -> LOW
                "very_low" -> VERY_LOW
                else -> throw IllegalArgumentException("unsupported quality: $value")
            }
    }
}

enum class NativeVideoResolutionPreset(
    val jsonValue: String,
    val maxWidth: Int,
    val maxHeight: Int,
) {
    P240("240p", 426, 240),
    P360("360p", 640, 360),
    P480("480p", 854, 480),
    P720("720p", 1280, 720),
    P1080("1080p", 1920, 1080);

    companion object {
        fun parse(value: String?): NativeVideoResolutionPreset? =
            when (value?.takeIf { it.isNotBlank() }) {
                null -> null
                "240p" -> P240
                "360p" -> P360
                "480p" -> P480
                "720p" -> P720
                "1080p" -> P1080
                else -> throw IllegalArgumentException("unsupported resolution_preset: $value")
            }
    }
}

data class NativeVideoCompressionInput(
    val kind: String,
    val localPath: String?,
    val uri: String?,
)

data class NativeVideoCompressionOutput(
    val kind: String,
    val localPath: String?,
    val fileName: String?,
)

data class NativeVideoCompressionOptions(
    val quality: NativeVideoCompressionQuality = NativeVideoCompressionQuality.MEDIUM,
    val isMinBitrateCheckEnabled: Boolean = true,
    val videoBitrateMbps: Int? = null,
    val disableAudio: Boolean = false,
    val keepOriginalResolution: Boolean = false,
    val maxWidth: Int? = null,
    val maxHeight: Int? = null,
    val resolutionPreset: NativeVideoResolutionPreset? = null,
    val outputContainer: String = "mp4",
)

data class NativeVideoTargetSize(
    val maxWidth: Int,
    val maxHeight: Int,
)

fun NativeVideoCompressionOptions.targetSize(): NativeVideoTargetSize? =
    when {
        keepOriginalResolution -> null
        maxWidth != null && maxHeight != null -> NativeVideoTargetSize(maxWidth, maxHeight)
        maxWidth != null -> NativeVideoTargetSize(maxWidth, Int.MAX_VALUE)
        maxHeight != null -> NativeVideoTargetSize(Int.MAX_VALUE, maxHeight)
        resolutionPreset != null -> NativeVideoTargetSize(
            resolutionPreset.maxWidth,
            resolutionPreset.maxHeight,
        )
        else -> null
    }

enum class NativeVideoCompressionSkipReason(val jsonValue: String) {
    SOURCE_QUALITY_BELOW_TARGET("source_quality_below_target"),
}

sealed interface NativeVideoCompressionSkipDecision {
    data object Encode : NativeVideoCompressionSkipDecision
    data class CopySource(val reason: NativeVideoCompressionSkipReason) : NativeVideoCompressionSkipDecision
}

object NativeVideoCompressionQualityPolicy {
    fun targetBitrate(quality: NativeVideoCompressionQuality): Int =
        when (quality) {
            NativeVideoCompressionQuality.VERY_HIGH -> 8_000_000
            NativeVideoCompressionQuality.HIGH -> 5_000_000
            NativeVideoCompressionQuality.MEDIUM -> 2_500_000
            NativeVideoCompressionQuality.LOW -> 1_200_000
            NativeVideoCompressionQuality.VERY_LOW -> 600_000
        }

    fun skipDecision(
        sourceBitrate: Int?,
        sourceWidth: Int?,
        sourceHeight: Int?,
        options: NativeVideoCompressionOptions,
    ): NativeVideoCompressionSkipDecision {
        if (!options.isMinBitrateCheckEnabled) {
            return NativeVideoCompressionSkipDecision.Encode
        }
        val targetSize = options.targetSize()
        if (
            targetSize != null &&
            sourceWidth != null &&
            sourceHeight != null &&
            sourceWidth <= targetSize.maxWidth &&
            sourceHeight <= targetSize.maxHeight
        ) {
            return NativeVideoCompressionSkipDecision.CopySource(
                NativeVideoCompressionSkipReason.SOURCE_QUALITY_BELOW_TARGET,
            )
        }
        val targetBitrate = options.videoBitrateMbps?.times(1_000_000)
            ?: targetBitrate(options.quality)
        if (sourceBitrate != null && sourceBitrate <= targetBitrate) {
            return NativeVideoCompressionSkipDecision.CopySource(
                NativeVideoCompressionSkipReason.SOURCE_QUALITY_BELOW_TARGET,
            )
        }
        return NativeVideoCompressionSkipDecision.Encode
    }
}

data class NativeVideoCompressionRequest(
    val input: NativeVideoCompressionInput,
    val output: NativeVideoCompressionOutput,
    val options: NativeVideoCompressionOptions,
) {
    companion object {
        fun parse(json: String): NativeVideoCompressionRequest {
            val root = JSONObject(json)
            val input = root.getJSONObject("input")
            val output = root.getJSONObject("output")
            val options = root.optJSONObject("options") ?: JSONObject()
            return NativeVideoCompressionRequest(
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
                options = NativeVideoCompressionOptions(
                    quality = NativeVideoCompressionQuality.parse(options.optString("quality", "medium")),
                    isMinBitrateCheckEnabled = options.optBoolean("is_min_bitrate_check_enabled", true),
                    videoBitrateMbps = options.optionalInt("video_bitrate_mbps"),
                    disableAudio = options.optBoolean("disable_audio", false),
                    keepOriginalResolution = options.optBoolean("keep_original_resolution", false),
                    maxWidth = options.optionalInt("max_width"),
                    maxHeight = options.optionalInt("max_height"),
                    resolutionPreset = NativeVideoResolutionPreset.parse(options.optionalString("resolution_preset")),
                    outputContainer = options.optString("output_container", "mp4"),
                ),
            )
        }
    }
}

enum class NativeVideoCompressionStatus(val jsonValue: String) {
    RUNNING("running"),
    COMPLETED("completed"),
    FAILED("failed"),
    CANCELLED("cancelled"),
}

data class NativeVideoCompressionResult(
    val engine: String = "native-light-compressor",
    val platform: String,
    val status: NativeVideoCompressionStatus,
    val taskId: String? = null,
    val inputPath: String? = null,
    val outputPath: String? = null,
    val outputSize: Long? = null,
    val quality: NativeVideoCompressionQuality? = null,
    val durationMs: Long? = null,
    val width: Int? = null,
    val height: Int? = null,
    val videoCodec: String? = null,
    val audioCopied: Boolean? = null,
    val sourceCopied: Boolean? = null,
    val skippedReencode: Boolean? = null,
    val skipReason: NativeVideoCompressionSkipReason? = null,
    val errorCode: String? = null,
    val message: String? = null,
) {
    fun toJson(): String {
        val value = JSONObject()
            .put("engine", engine)
            .put("platform", platform)
            .put("status", status.jsonValue)
        value.putOptional("task_id", taskId)
        value.putOptional("input_path", inputPath)
        value.putOptional("output_path", outputPath)
        value.putOptional("output_size", outputSize)
        value.putOptional("quality", quality?.jsonValue())
        value.putOptional("duration_ms", durationMs)
        value.putOptional("width", width)
        value.putOptional("height", height)
        value.putOptional("video_codec", videoCodec)
        value.putOptional("audio_copied", audioCopied)
        value.putOptional("source_copied", sourceCopied)
        value.putOptional("skipped_reencode", skippedReencode)
        value.putOptional("skip_reason", skipReason?.jsonValue)
        value.putOptional("error_code", errorCode)
        value.putOptional("message", message)
        return value.toString()
    }
}

internal fun JSONObject.optionalInt(name: String): Int? =
    if (has(name) && !isNull(name)) getInt(name) else null

internal fun JSONObject.optionalString(name: String): String? =
    if (has(name) && !isNull(name)) getString(name) else null

internal fun JSONObject.putOptional(name: String, value: Any?): JSONObject {
    if (value != null) {
        put(name, value)
    }
    return this
}
