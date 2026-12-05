package co.mp.sdk.media.nativecompressor

import android.media.MediaCodec
import android.media.MediaFormat
import android.media.MediaMuxer
import android.os.Build
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.Metadata
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.MediaFormatUtil
import androidx.media3.common.util.UnstableApi
import androidx.media3.container.Mp4LocationData
import androidx.media3.muxer.Muxer
import com.google.common.collect.ImmutableList
import java.io.IOException
import java.nio.ByteBuffer

/** Writes application H.264/AAC tracks with a video timescale divisible by the requested cadence. */
@OptIn(UnstableApi::class)
internal class AndroidCadenceMuxer private constructor(
    private val muxer: MediaMuxer,
    private val fps: Int,
    private val durationUs: Long,
) : Muxer {
    /** Creates a dedicated writer for an application export with an explicit frame rate. */
    class Factory(private val fps: Int, private val durationMs: Long) : Muxer.Factory {
        /** Opens the SDK's unpublished draft. */
        override fun create(path: String): Muxer = try {
            AndroidCadenceMuxer(MediaMuxer(path, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4), fps, durationMs * 1_000)
        } catch (error: IOException) {
            throw Muxer.MuxerException("Cannot open composition muxer", error)
        }

        /** Advertises the same two formats as the fixed-rate application encoder. */
        override fun getSupportedSampleMimeTypes(trackType: Int): ImmutableList<String> = when (trackType) {
            C.TRACK_TYPE_VIDEO -> ImmutableList.of(MimeTypes.VIDEO_H264)
            C.TRACK_TYPE_AUDIO -> ImmutableList.of(MimeTypes.AUDIO_AAC)
            else -> ImmutableList.of()
        }
    }

    private class Track(val index: Int) : Muxer.TrackToken {
        var lastTimeUs: Long? = null
        var offsetUs = 0L
    }

    private var video: Track? = null
    private var started = false
    private var closed = false

    /** Registers a codec track, preserving the exact integer duration of each full video frame. */
    override fun addTrack(format: Format): Muxer.TrackToken = try {
        val mime = checkNotNull(format.sampleMimeType)
        val isVideo = mime == MimeTypes.VIDEO_H264
        val mediaFormat = when (mime) {
            MimeTypes.VIDEO_H264 -> MediaFormat.createVideoFormat(mime, format.width, format.height).apply {
                // MediaMuxer forwards this value to the MPEG-4 writer's track clock.
                setInteger("time-scale", fps * 1_000)
                MediaFormatUtil.maybeSetColorInfo(this, format.colorInfo)
                muxer.setOrientationHint(format.rotationDegrees)
            }
            MimeTypes.AUDIO_AAC -> MediaFormat.createAudioFormat(mime, format.sampleRate, format.channelCount).apply {
                MediaFormatUtil.maybeSetString(this, MediaFormat.KEY_LANGUAGE, format.language)
            }
            else -> throw IllegalArgumentException("Unsupported application composition track")
        }
        MediaFormatUtil.setCsdBuffers(mediaFormat, format.initializationData)
        Track(muxer.addTrack(mediaFormat)).also { if (isVideo) video = it }
    } catch (error: RuntimeException) {
        throw Muxer.MuxerException("Cannot configure composition track", error)
    }

    /** Writes encoded samples and preserves the older Android muxer's timestamp ordering requirements. */
    override fun writeSampleData(token: Muxer.TrackToken, data: ByteBuffer, info: MediaCodec.BufferInfo) {
        val track = token as Track
        try {
            if (!started) {
                muxer.start()
                started = true
            }
            if (Build.VERSION.SDK_INT < 30 && track.lastTimeUs == null && info.presentationTimeUs < 0) {
                track.offsetUs = -info.presentationTimeUs
            }
            val timeUs = info.presentationTimeUs + track.offsetUs
            if (Build.VERSION.SDK_INT <= 24 || track.offsetUs != 0L) {
                check(timeUs >= (track.lastTimeUs ?: 0))
            }
            val sample = MediaCodec.BufferInfo().apply { set(info.offset, info.size, timeUs, info.flags) }
            muxer.writeSampleData(track.index, data, sample)
            track.lastTimeUs = timeUs
        } catch (error: RuntimeException) {
            throw Muxer.MuxerException("Cannot write composition sample", error)
        }
    }

    /** Keeps the location metadata recognized by Media3's framework writer. */
    override fun addMetadataEntry(metadata: Metadata.Entry) {
        if (metadata is Mp4LocationData) muxer.setLocation(metadata.latitude, metadata.longitude)
    }

    /** Shortens the final picture to the requested end and releases the writer on every exit. */
    override fun close() {
        if (closed) return
        closed = true
        var failure: RuntimeException? = null
        try {
            if (started) {
                video?.takeIf { it.lastTimeUs != null }?.let { track ->
                    val end = MediaCodec.BufferInfo().apply {
                        set(0, 0, durationUs + track.offsetUs, MediaCodec.BUFFER_FLAG_END_OF_STREAM)
                    }
                    muxer.writeSampleData(track.index, ByteBuffer.allocateDirect(0), end)
                }
                muxer.stop()
            }
        } catch (error: RuntimeException) {
            failure = error
        } finally {
            try {
                muxer.release()
            } catch (error: RuntimeException) {
                if (failure == null) failure = error else failure.addSuppressed(error)
            }
        }
        failure?.let { throw Muxer.MuxerException("Cannot finish composition muxer", it) }
    }
}
