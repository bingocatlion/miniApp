package co.mp.sdk.media.nativecomposition

import android.media.MediaExtractor
import android.media.MediaFormat
import android.net.Uri
import android.util.Log
import androidx.annotation.OptIn
import androidx.media3.common.MediaItem
import androidx.media3.common.util.UnstableApi
import androidx.media3.effect.Presentation
import androidx.media3.transformer.Composition
import androidx.media3.transformer.EditedMediaItem
import androidx.media3.transformer.EditedMediaItemSequence
import androidx.media3.transformer.Effects
import co.mp.sdk.PlatformRequestFailure
import co.mp.sdk.SdkException
import co.mp.sdk.media.nativecompressor.AndroidVideoExport
import org.json.JSONObject
import java.io.File
import kotlin.math.abs

/** Builds and verifies an application-owned MP4 timeline on Android. */
@OptIn(UnstableApi::class)
internal class AndroidAppVideoComposition(request: JSONObject, audioScratch: File) {
    val composition: Composition
    val encodeAudio: Boolean
    val alignAudio: Boolean
    val durationMs: Long
    val fps: Int?
    private val width: Int
    private val height: Int
    private val durationUs: Long
    private val frameToleranceUs: Long
    private val hasAudio: Boolean

    init {
        val timeline = request.getJSONObject("timeline")
        val tracks = timeline.getJSONArray("tracks").let { values -> (0 until values.length()).map(values::getJSONObject) }
        val track = tracks.singleOrNull { it.getString("kind") == "video" } ?: throw unsupported()
        val extraAudio = tracks.filter { it.getString("kind") == "audio" }
        val overlays = tracks.filter { it.getString("kind") in setOf("image", "tgs", "webm") }
        if (tracks.size != 1 + extraAudio.size + overlays.size ||
            !usesDefaultTransform(track.optJSONObject("transform"))
        ) throw unsupported()
        val output = request.getJSONObject("output")
        fps = if (output.has("fps")) {
            val number = output.opt("fps") as? Number ?: throw unsupported()
            number.toInt().takeIf { it in 1..240 && number.toDouble() == it.toDouble() } ?: throw unsupported()
        } else null
        val audio = output.optString("audio_codec", "aac").trim().lowercase()
        val audioPolicy = output.optString("audio_mix_policy", "replace").trim().ifEmpty { "replace" }
        if (!output.keys().asSequence().all(supportedOutputFields::contains) ||
            !output.optString("container", "mp4").equals("mp4", ignoreCase = true) ||
            !output.optString("video_codec", "h264").equals("h264", ignoreCase = true) ||
            output.optString("orientation_policy", "bake") != "bake" || output.optString("quality", "high") != "high" ||
            audio !in setOf("aac", "none") || audioPolicy !in setOf("replace", "keep_original", "mix", "none")
        ) throw unsupported()

        val resolution = output.getJSONObject("resolution")
        width = resolution.getInt("width")
        height = resolution.getInt("height")
        durationMs = timeline.getLong("duration_ms")
        val time = track.optJSONObject("time") ?: JSONObject()
        val sourceStartMs = time.optLong("source_start_ms")
        if (width <= 0 || height <= 0 || durationMs !in 1L..(Long.MAX_VALUE / 1_000) ||
            time.optLong("start_ms") != 0L || time.optLong("duration_ms", durationMs) != durationMs ||
            sourceStartMs !in 0L..(Long.MAX_VALUE / 1_000 - durationMs)
        ) throw unsupported()
        durationUs = durationMs * 1_000
        val sourceEndMs = sourceStartMs + durationMs
        val source = File(track.getJSONObject("source").getString("local_path"))
        val streams = readTracks(source)
        val video = streams.filter { it.getString(MediaFormat.KEY_MIME)?.startsWith("video/") == true }.singleOrNull()
            ?: throw unsupported()
        val audioStreams = streams.filter { it.getString(MediaFormat.KEY_MIME)?.startsWith("audio/") == true }
        if (!video.containsKey(MediaFormat.KEY_DURATION) || video.getLong(MediaFormat.KEY_DURATION) < sourceEndMs * 1_000) {
            throw unsupported()
        }
        val useAudio = audio == "aac" && audioPolicy != "none"
        if (useAudio && audioPolicy == "replace" && extraAudio.size > 1) throw unsupported()
        val keepOriginal = useAudio && (audioPolicy != "replace" || extraAudio.isEmpty())
        if (keepOriginal && audioStreams.size > 1) throw unsupported()
        val inputAudio = audioStreams.singleOrNull()
        val originalHasAudio = keepOriginal && inputAudio != null &&
            (!inputAudio.containsKey(MediaFormat.KEY_DURATION) || inputAudio.getLong(MediaFormat.KEY_DURATION) > sourceStartMs * 1_000)
        val originalSampleRate = inputAudio?.takeIf { originalHasAudio && it.containsKey(MediaFormat.KEY_SAMPLE_RATE) }
            ?.getInteger(MediaFormat.KEY_SAMPLE_RATE)?.takeIf { it > 0 }
        val addedAudio = if (useAudio && audioPolicy != "keep_original") {
            AndroidCompositionAudio.sequences(extraAudio, durationMs, originalSampleRate, audioScratch)
        } else {
            emptyList()
        }
        alignAudio = addedAudio.isNotEmpty()
        hasAudio = originalHasAudio || addedAudio.isNotEmpty()
        encodeAudio = addedAudio.isNotEmpty() ||
            (originalHasAudio && inputAudio?.getString(MediaFormat.KEY_MIME) != MediaFormat.MIMETYPE_AUDIO_AAC)
        val sourceFps = if (video.containsKey(MediaFormat.KEY_FRAME_RATE)) video.getInteger(MediaFormat.KEY_FRAME_RATE) else 30
        frameToleranceUs = if (fps == null) 1_000_000L / sourceFps.coerceAtLeast(1) + 1_000 else 1_000L

        val readEndMs = AndroidCompositionVideoClock.sourceReadEndMs(
            source, sourceEndMs, video.getLong(MediaFormat.KEY_DURATION),
        )
        val needsLookahead = readEndMs > sourceEndMs
        if (needsLookahead) Log.d("MpAndroidComposition", "Reading ${readEndMs - sourceEndMs} ms of video codec lookahead")
        val timelineEffects = if (needsLookahead || fps != null) {
            listOf(AndroidCompositionVideoClock.effect(durationUs, fps))
        } else {
            emptyList()
        }
        val imageEffects = AndroidImageCompositionLayers.effects(overlays, width, height, durationUs)
        val item = EditedMediaItem.Builder(clippedMediaItem(source, sourceStartMs, readEndMs))
            .setRemoveAudio(!originalHasAudio || needsLookahead)
            .setEffects(Effects(emptyList(), listOf(
                Presentation.createForWidthAndHeight(width, height, Presentation.LAYOUT_SCALE_TO_FIT),
                AndroidVideoExport.forceVideoEncoding,
            ) + timelineEffects + imageEffects))
            .build()
        val original = if (originalHasAudio && needsLookahead) {
            listOf(EditedMediaItemSequence(EditedMediaItem.Builder(clippedMediaItem(source, sourceStartMs, sourceEndMs))
                .setRemoveVideo(true).build()))
        } else {
            emptyList()
        }
        composition = Composition.Builder(listOf(EditedMediaItemSequence(item)) + original + addedAudio).build()
    }

    /** Reads the muxed output to confirm the display canvas, duration and actual track codecs. */
    fun verify(output: File) {
        val streams = readTracks(output)
        val video = streams.singleOrNull { it.getString(MediaFormat.KEY_MIME) == MediaFormat.MIMETYPE_VIDEO_AVC }
            ?: throw unsupported()
        val audioCount = streams.count { it.getString(MediaFormat.KEY_MIME) == MediaFormat.MIMETYPE_AUDIO_AAC }
        if (audioCount != (if (hasAudio) 1 else 0) || streams.size != 1 + audioCount) throw unsupported()
        val encodedWidth = video.getInteger(MediaFormat.KEY_WIDTH)
        val encodedHeight = video.getInteger(MediaFormat.KEY_HEIGHT)
        val rotation = if (video.containsKey(MediaFormat.KEY_ROTATION)) video.getInteger(MediaFormat.KEY_ROTATION) else 0
        val (displayWidth, displayHeight) = if (rotation == 90 || rotation == 270) {
            encodedHeight to encodedWidth
        } else {
            encodedWidth to encodedHeight
        }
        val actualDuration = if (video.containsKey(MediaFormat.KEY_DURATION)) video.getLong(MediaFormat.KEY_DURATION) else 0L
        Log.d(
            "MpAndroidComposition",
            "Composition track ${displayWidth}x$displayHeight for $actualDuration µs (requested ${width}x$height for $durationUs µs)",
        )
        if (displayWidth != width || displayHeight != height || actualDuration <= 0 ||
            abs(actualDuration - durationUs) > frameToleranceUs
        ) throw unsupported()
        fps?.let { AndroidCompositionVideoClock.verifyCadence(output, durationUs, it) }
    }

    companion object {
        private val supportedOutputFields = setOf(
            "container", "video_codec", "audio_codec", "audio_mix_policy", "orientation_policy", "quality", "resolution", "fps",
        )

        /** Reads all tracks while ensuring the extractor closes on validation failure. */
        fun readTracks(file: File): List<MediaFormat> {
            val extractor = MediaExtractor()
            try {
                extractor.setDataSource(file.absolutePath)
                return (0 until extractor.trackCount).map(extractor::getTrackFormat)
            } finally {
                extractor.release()
            }
        }

        /** Maps millisecond source bounds to a clipped local Media3 item. */
        fun clippedMediaItem(source: File, startMs: Long, endMs: Long): MediaItem {
            val clip = MediaItem.ClippingConfiguration.Builder().setStartPositionMs(startMs).setEndPositionMs(endMs).build()
            return MediaItem.Builder().setUri(Uri.fromFile(source)).setClippingConfiguration(clip).build()
        }

        /** Accepts either an implicit fit or the equivalent written base-track defaults. */
        private fun usesDefaultTransform(transform: JSONObject?): Boolean {
            if (transform == null) return true
            return transform.keys().asSequence().all { key ->
                when (key) {
                    "coordinate_space" -> transform.optString(key) == "normalized"
                    "center", "anchor" -> transform.optJSONObject(key)?.let {
                        it.optDouble("x") == 0.5 && it.optDouble("y") == 0.5
                    } == true
                    "size" -> transform.optJSONObject(key)?.let {
                        it.optDouble("width") == 1.0 && it.optDouble("height") == 1.0
                    } == true
                    "rotation_deg", "z_index" -> transform.optDouble(key) == 0.0
                    "scale", "opacity" -> transform.optDouble(key) == 1.0
                    "mirrored" -> transform.opt(key) == false
                    else -> false
                }
            }
        }

        /** Returns a stable codec or timeline capability error without local filenames. */
        fun unsupported(): SdkException = SdkException.FileOperationException(
            PlatformRequestFailure(9016, "sdk.media_unsupported", "Native composition unavailable", null, false, null, "R0"),
        )
    }
}
