package co.mp.sdk.media.nativecomposition

import android.media.MediaExtractor
import android.media.MediaFormat
import android.util.Log
import androidx.annotation.OptIn
import androidx.media3.common.GlTextureInfo
import androidx.media3.common.util.UnstableApi
import androidx.media3.effect.FrameCache
import androidx.media3.effect.GlEffect
import androidx.media3.effect.GlShaderProgram
import java.io.File
import java.util.BitSet
import kotlin.math.abs

/** Keeps decoder lookahead separate from the video frames that belong to the output timeline. */
@OptIn(UnstableApi::class)
internal object AndroidCompositionVideoClock {
    /** Finds any decoding-order sample beyond the cut that precedes a picture inside the cut. */
    fun sourceReadEndMs(source: File, endMs: Long, sourceDurationUs: Long): Long {
        val endUs = endMs * 1_000
        if (endUs >= sourceDurationUs) return endMs
        return inspectVideo(source) { extractor ->
            extractor.seekTo(endUs - 1, MediaExtractor.SEEK_TO_PREVIOUS_SYNC)
            var farthestUs = endUs - 1
            var requiredUs = farthestUs
            var sawLaterSync = false
            while (extractor.sampleTime >= 0) {
                val timeUs = extractor.sampleTime
                if (timeUs >= endUs && (extractor.sampleFlags and MediaExtractor.SAMPLE_FLAG_SYNC) != 0) {
                    // Also examine leading pictures whose PTS can precede the next random access point.
                    if (sawLaterSync) break
                    sawLaterSync = true
                }
                farthestUs = maxOf(farthestUs, timeUs)
                if (timeUs < endUs) requiredUs = farthestUs
                extractor.advance()
            }
            // Media3's clipping end is exclusive. Include every required sample at millisecond precision.
            requiredUs / 1_000 + 1
        }
    }

    /** Clips decoded frames and optionally samples them on a fixed output cadence. */
    fun effect(durationUs: Long, fps: Int?): GlEffect = GlEffect { context, useHdr ->
        if (fps == null) {
            TimelineShader(FrameCache(1).toGlShaderProgram(context, useHdr), durationUs)
        } else {
            CadenceShader(FrameCache(2).toGlShaderProgram(context, useHdr), durationUs, fps)
        }
    }

    /** Computes a sample timestamp from its index without accumulating frame interval rounding. */
    fun timestampUs(index: Long, fps: Int): Long =
        index / fps * 1_000_000 + (index % fps * 1_000_000 + fps / 2) / fps

    /** Confirms the MP4 contains each requested timestamp exactly once, even if decode order differs. */
    fun verifyCadence(file: File, durationUs: Long, fps: Int) {
        val count = durationUs / 1_000_000 * fps + (durationUs % 1_000_000 * fps + 999_999) / 1_000_000
        if (count !in 1..Int.MAX_VALUE.toLong()) throw AndroidAppVideoComposition.unsupported()
        val samples = BitSet()
        inspectVideo(file) { extractor ->
            while (extractor.sampleTime >= 0) {
                val pts = extractor.sampleTime
                val index = pts / 1_000_000 * fps + (pts % 1_000_000 * fps + 500_000) / 1_000_000
                if (pts >= durationUs || index >= count || abs(pts - timestampUs(index, fps)) > 2 || samples[index.toInt()]) {
                    throw AndroidAppVideoComposition.unsupported()
                }
                samples.set(index.toInt())
                extractor.advance()
            }
        }
        if (samples.cardinality().toLong() != count) throw AndroidAppVideoComposition.unsupported()
        Log.d("MpAndroidComposition", "Verified $count video samples at $fps fps")
    }

    /** Selects the sole video stream and closes the extractor after the caller reads its samples. */
    private inline fun <T> inspectVideo(file: File, inspect: (MediaExtractor) -> T): T {
        val extractor = MediaExtractor()
        try {
            extractor.setDataSource(file.absolutePath)
            val video = (0 until extractor.trackCount).singleOrNull {
                extractor.getTrackFormat(it).getString(MediaFormat.KEY_MIME)?.startsWith("video/") == true
            } ?: throw AndroidAppVideoComposition.unsupported()
            extractor.selectTrack(video)
            return inspect(extractor)
        } finally {
            extractor.release()
        }
    }

    /** Filters decoded pictures at the timeline boundary on the GL thread. */
    private class TimelineShader(
        private val cache: GlShaderProgram,
        private val durationUs: Long,
    ) : GlShaderProgram by cache {
        /** Keeps cache ownership for dropped frames and forwards the remaining output callbacks. */
        override fun setOutputListener(listener: GlShaderProgram.OutputListener) {
            cache.setOutputListener(object : GlShaderProgram.OutputListener {
                override fun onOutputFrameAvailable(texture: GlTextureInfo, presentationTimeUs: Long) {
                    if (presentationTimeUs in 0 until durationUs) {
                        listener.onOutputFrameAvailable(texture, presentationTimeUs)
                    } else {
                        cache.releaseOutputFrame(texture)
                    }
                }

                override fun onCurrentOutputStreamEnded() {
                    listener.onCurrentOutputStreamEnded()
                }
            })
        }
    }

    /** Keeps two cached pictures and sends one output at a time under downstream backpressure. */
    private class CadenceShader(
        private val cache: GlShaderProgram,
        private val durationUs: Long,
        private val fps: Int,
    ) : GlShaderProgram by cache {
        private data class Picture(val texture: GlTextureInfo, val timeUs: Long)

        private lateinit var output: GlShaderProgram.OutputListener
        private var current: Picture? = null
        private var upcoming: Picture? = null
        private var nextIndex = 0L
        private var inFlight: GlTextureInfo? = null
        private var inputEnded = false
        private var endSent = false

        /** Routes cached textures through the cadence scheduler while preserving the cache's input contract. */
        override fun setOutputListener(listener: GlShaderProgram.OutputListener) {
            output = listener
            cache.setOutputListener(object : GlShaderProgram.OutputListener {
                override fun onOutputFrameAvailable(texture: GlTextureInfo, presentationTimeUs: Long) {
                    if (presentationTimeUs !in 0 until durationUs) {
                        cache.releaseOutputFrame(texture)
                        return
                    }
                    val picture = Picture(texture, presentationTimeUs)
                    if (current == null) current = picture else upcoming = picture
                    drain()
                }

                override fun onCurrentOutputStreamEnded() {
                    inputEnded = true
                    drain()
                }
            })
        }

        /** Reuses the cached pixels after the downstream shader stops reading the texture. */
        override fun releaseOutputFrame(texture: GlTextureInfo) {
            if (texture !== inFlight) return
            inFlight = null
            drain()
        }

        /** Resets the cadence when Media3 discards all outstanding input and output. */
        override fun flush() {
            current = null
            upcoming = null
            nextIndex = 0
            inFlight = null
            inputEnded = false
            endSent = false
            cache.flush()
        }

        /** Advances past undersampled pictures or repeats the most recent picture at the next output time. */
        private fun drain() {
            if (inFlight != null || endSent) return
            while (true) {
                val picture = current
                val next = upcoming
                if (picture != null && (next != null || inputEnded)) {
                    val pts = timestampUs(nextIndex, fps)
                    if (pts < (next?.timeUs ?: durationUs)) {
                        nextIndex++
                        inFlight = picture.texture
                        output.onOutputFrameAvailable(picture.texture, pts)
                        return
                    }
                    current = next
                    upcoming = null
                    cache.releaseOutputFrame(picture.texture)
                } else {
                    if (inputEnded && picture == null) {
                        endSent = true
                        output.onCurrentOutputStreamEnded()
                    }
                    return
                }
            }
        }
    }
}
