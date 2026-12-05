package co.mp.sdk.media.nativecompressor

import android.media.MediaCodec
import android.util.Log
import androidx.annotation.OptIn
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.UnstableApi
import androidx.media3.muxer.Muxer
import androidx.media3.transformer.Codec
import java.nio.ByteBuffer

/** Aligns the encoded AAC samples of a composed audio graph to the video timeline. */
@OptIn(UnstableApi::class)
internal class AndroidAacTimeline(private val durationMs: Long) {
    @Volatile
    private var encoderName: String? = null

    /** Observes the actual AAC encoder chosen by Media3 without changing codec selection. */
    fun observe(factory: Codec.EncoderFactory): Codec.EncoderFactory = object : Codec.EncoderFactory by factory {
        override fun createForAudioEncoding(format: Format): Codec =
            factory.createForAudioEncoding(format).also { encoderName = it.name }
    }

    /** Keeps one alignment state per muxer and forwards the video track without modification. */
    fun align(factory: Muxer.Factory): Muxer.Factory = object : Muxer.Factory by factory {
        override fun create(path: String): Muxer = AlignedMuxer(factory.create(path))
    }

    /** Excludes AAC priming packets, rebases audio PTS, and constrains padding to the video end. */
    private inner class AlignedMuxer(private val muxer: Muxer) : Muxer by muxer {
        private var audio: Muxer.TrackToken? = null
        private var packetsToSkip = 0
        private var firstPacketUs: Long? = null
        private var firstKeptUs: Long? = null
        private var writtenAudio = false

        override fun addTrack(format: Format): Muxer.TrackToken {
            val token = muxer.addTrack(format)
            if (format.sampleMimeType == MimeTypes.AUDIO_AAC) {
                audio = token
                val delay = when {
                    format.encoderDelay > 0 -> format.encoderDelay
                    encoderName in platformAacEncoders -> AAC_LC_FRAME_SAMPLES * 2
                    else -> 0
                }
                packetsToSkip = delay / AAC_LC_FRAME_SAMPLES
                Log.d("MpAndroidComposition", "AAC encoder $encoderName reports or uses $delay priming samples")
            }
            return token
        }

        override fun writeSampleData(token: Muxer.TrackToken, data: ByteBuffer, info: MediaCodec.BufferInfo) {
            if (token != audio) {
                muxer.writeSampleData(token, data, info)
                return
            }
            val first = firstPacketUs ?: info.presentationTimeUs.also { firstPacketUs = it }
            if (packetsToSkip > 0) {
                packetsToSkip--
                return
            }
            val kept = firstKeptUs ?: info.presentationTimeUs.also { firstKeptUs = it }
            val playbackUs = first.coerceAtLeast(0) + info.presentationTimeUs - kept
            if (playbackUs >= durationMs * 1_000L) return
            val aligned = MediaCodec.BufferInfo().apply { set(info.offset, info.size, playbackUs, info.flags) }
            muxer.writeSampleData(token, data, aligned)
            writtenAudio = true
        }

        override fun close() {
            try {
                if (writtenAudio) {
                    val eos = MediaCodec.BufferInfo().apply {
                        set(0, 0, durationMs * 1_000L, MediaCodec.BUFFER_FLAG_END_OF_STREAM)
                    }
                    muxer.writeSampleData(checkNotNull(audio), ByteBuffer.allocateDirect(0), eos)
                }
            } finally {
                muxer.close()
            }
        }
    }

    companion object {
        private const val AAC_LC_FRAME_SAMPLES = 1_024
        private val platformAacEncoders = setOf("c2.android.aac.encoder", "OMX.google.aac.encoder")

        /** Reserves four AAC frames to flush delayed input before trimming the final packet. */
        fun paddingMs(sampleRate: Int): Long = (4_000L * AAC_LC_FRAME_SAMPLES + sampleRate - 1) / sampleRate
    }
}
