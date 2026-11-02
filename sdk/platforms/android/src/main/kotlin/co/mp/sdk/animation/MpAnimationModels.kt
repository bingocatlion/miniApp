package co.mp.sdk.animation

import org.json.JSONObject

data class MpAnimationMetadata(
    val assetId: String,
    val format: String,
    val width: Int,
    val height: Int,
    val frameCount: Int,
    val frameRate: Double,
    val durationMs: Long,
) {
    companion object {
        fun fromJson(json: String): MpAnimationMetadata {
            val value = JSONObject(json)
            return MpAnimationMetadata(
                assetId = value.getString("asset_id"),
                format = value.getString("format"),
                width = value.getInt("width"),
                height = value.getInt("height"),
                frameCount = value.getInt("frame_count"),
                frameRate = value.getDouble("frame_rate"),
                durationMs = value.getLong("duration_ms"),
            )
        }
    }
}

data class MpWebmEmojiFrameSequence(
    val fileId: String,
    val sourceFileId: String,
    val format: String,
    val frameDurationMs: Long,
    val frames: List<String>,
    val frameRecords: List<MpWebmEmojiFrameRecord>,
) {
    companion object {
        fun fromJson(json: String): MpWebmEmojiFrameSequence {
            val value = JSONObject(json)
            val frameValues = value.getJSONArray("frames")
            val records = buildList {
                for (index in 0 until frameValues.length()) {
                    val frame = frameValues.get(index)
                    if (frame is String) {
                        add(
                            MpWebmEmojiFrameRecord(
                                path = frame,
                                format = MpWebmEmojiFrameFormat.PNG,
                            ),
                        )
                    } else {
                        val frameObject = frame as? JSONObject
                            ?: throw IllegalArgumentException("Invalid WebM frame record at index $index")
                        add(
                            MpWebmEmojiFrameRecord(
                                path = frameObject.getString("path"),
                                format = MpWebmEmojiFrameFormat.RGBA8_UNPREMULTIPLIED,
                                width = frameObject.getInt("width"),
                                height = frameObject.getInt("height"),
                                byteCount = frameObject.getInt("byte_count"),
                            ),
                        )
                    }
                }
            }
            return MpWebmEmojiFrameSequence(
                fileId = value.getString("file_id"),
                sourceFileId = value.getString("source_file_id"),
                format = value.optString("format", records.firstOrNull()?.format?.wireValue ?: "png"),
                frameDurationMs = value.getLong("frame_duration_ms").coerceAtLeast(1L),
                frames = records.map { it.path },
                frameRecords = records,
            )
        }
    }
}

enum class MpWebmEmojiFrameFormat(val wireValue: String) {
    PNG("png"),
    RGBA8_UNPREMULTIPLIED("rgba8_unpremultiplied"),
}

data class MpWebmEmojiFrameRecord(
    val path: String,
    val format: MpWebmEmojiFrameFormat,
    val width: Int? = null,
    val height: Int? = null,
    val byteCount: Int? = null,
) {
    val cacheKey: String
        get() = "${format.wireValue}:$path"
}

data class MpMediaEngineCapabilities(
    val linked: Boolean,
    val engine: String,
    val hasVp9Decoder: Boolean,
    val reason: String?,
) {
    val canDecodeWebmVp9: Boolean
        get() = linked && hasVp9Decoder

    val unavailableReason: String
        get() = when {
            canDecodeWebmVp9 -> "FFmpeg VP9 decode is available"
            !reason.isNullOrBlank() -> reason
            !linked -> "native FFmpeg media processing is not linked in this SDK build"
            !hasVp9Decoder -> "linked FFmpeg does not expose a VP9 decoder"
            else -> "WebM VP9 decode is unavailable"
        }

    companion object {
        fun fromJson(json: String): MpMediaEngineCapabilities {
            val value = JSONObject(json)
            return MpMediaEngineCapabilities(
                linked = value.optBoolean("linked", false),
                engine = value.optString("engine", "unknown"),
                hasVp9Decoder = value.optBoolean("has_vp9_decoder", false),
                reason = value.optString("reason").takeIf { it.isNotBlank() && it != "null" },
            )
        }
    }
}
