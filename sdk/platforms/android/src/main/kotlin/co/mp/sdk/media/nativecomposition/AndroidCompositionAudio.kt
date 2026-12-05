package co.mp.sdk.media.nativecomposition

import android.media.MediaFormat
import android.net.Uri
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.audio.AudioProcessor.AudioFormat
import androidx.media3.common.audio.AudioProcessor.UnhandledAudioFormatException
import androidx.media3.common.audio.BaseAudioProcessor
import androidx.media3.common.util.UnstableApi
import androidx.media3.transformer.EditedMediaItem
import androidx.media3.transformer.EditedMediaItemSequence
import androidx.media3.transformer.Effects
import co.mp.sdk.media.nativecompressor.AndroidAacTimeline
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.roundToInt

/** Places external sounds on separate Media3 sequences so the transformer mixes their overlap. */
@OptIn(UnstableApi::class)
internal object AndroidCompositionAudio {
    /** Builds one clipped sound per sequence, including the silence before its timeline start. */
    fun sequences(
        tracks: List<JSONObject>, videoDurationMs: Long, originalSampleRate: Int?, scratch: File,
    ): List<EditedMediaItemSequence> = tracks.mapIndexed { index, track ->
        sequence(track, videoDurationMs, originalSampleRate, scratch, index)
    }

    /** Clips the source and prepares effects that run on the audio item before mixing. */
    private fun sequence(
        track: JSONObject, videoDurationMs: Long, originalSampleRate: Int?, scratch: File, index: Int,
    ): EditedMediaItemSequence {
        val source = File(track.getJSONObject("source").getString("local_path"))
        val format = AndroidAppVideoComposition.readTracks(source)
            .singleOrNull { it.getString(MediaFormat.KEY_MIME)?.startsWith("audio/") == true }
            ?: throw AndroidAppVideoComposition.unsupported()
        val time = track.optJSONObject("time") ?: JSONObject()
        val startMs = time.optLong("start_ms")
        val sourceStartMs = time.optLong("source_start_ms")
        if (!format.containsKey(MediaFormat.KEY_DURATION) || startMs !in 0L until videoDurationMs || sourceStartMs < 0) {
            throw AndroidAppVideoComposition.unsupported()
        }
        val availableMs = minOf(videoDurationMs - startMs, format.getLong(MediaFormat.KEY_DURATION) / 1_000L - sourceStartMs)
        val durationMs = minOf(time.optLong("duration_ms", availableMs), availableMs)
        val sampleRate = format.getInteger(MediaFormat.KEY_SAMPLE_RATE)
        val channelCount = format.getInteger(MediaFormat.KEY_CHANNEL_COUNT)
        val mix = track.optJSONObject("mix") ?: JSONObject()
        val gain = mix.optDouble("volume", track.optDouble("volume", 1.0))
        val fadeInMs = mix.optLong("fade_in_ms", track.optLong("fade_in_ms"))
        val fadeOutMs = mix.optLong("fade_out_ms", track.optLong("fade_out_ms"))
        if (durationMs <= 0 || sampleRate <= 0 || channelCount !in 1..2 || gain !in 0.0..4.0 ||
            fadeInMs !in 0L..durationMs || fadeOutMs !in 0L..(durationMs - fadeInMs)
        ) throw AndroidAppVideoComposition.unsupported()

        val clip = AndroidAppVideoComposition.clippedMediaItem(source, sourceStartMs, sourceStartMs + durationMs)
        val audio = EditedMediaItem.Builder(clip)
            .setRemoveVideo(true)
            .setEffects(Effects(listOf(GainEnvelope(gain, durationMs, fadeInMs, fadeOutMs)), emptyList()))
            .build()
        // Media3 1.4.1 has no gap item. A PCM silence item makes this sequence start at the correct time.
        if (!scratch.isDirectory && !scratch.mkdir()) throw IOException("Cannot create audio timeline workspace")
        val items = mutableListOf<EditedMediaItem>()
        if (startMs > 0) items += silenceItem(File(scratch, "head-$index.wav"), startMs, sampleRate, channelCount)
        items += audio
        val paddingMs = AndroidAacTimeline.paddingMs(minOf(sampleRate, originalSampleRate ?: sampleRate))
        val tailMs = videoDurationMs - (startMs + durationMs) + paddingMs
        items += silenceItem(File(scratch, "tail-$index.wav"), tailMs, sampleRate, channelCount)
        return EditedMediaItemSequence(items)
    }

    /** Writes a PCM WAV header and a zero-filled file range in the audio's source layout. */
    private fun silenceItem(path: File, durationMs: Long, sampleRate: Int, channelCount: Int): EditedMediaItem {
        val frameSize = channelCount * Short.SIZE_BYTES
        val maximumFrames = (0xFFFF_FFFFL - 36) / frameSize
        if (durationMs > maximumFrames * 1_000L / sampleRate || sampleRate > Int.MAX_VALUE / frameSize) {
            throw AndroidAppVideoComposition.unsupported()
        }
        val dataSize = durationMs * sampleRate / 1_000L * frameSize
        val header = ByteBuffer.allocate(44).order(ByteOrder.LITTLE_ENDIAN)
        header.put("RIFF".toByteArray()).putInt((36L + dataSize).toInt()).put("WAVEfmt ".toByteArray())
        header.putInt(16).putShort(1).putShort(channelCount.toShort()).putInt(sampleRate).putInt(sampleRate * frameSize)
        header.putShort(frameSize.toShort()).putShort(16).put("data".toByteArray()).putInt(dataSize.toInt())
        RandomAccessFile(path, "rw").use { output ->
            output.write(header.array())
            output.setLength(header.capacity() + dataSize)
        }
        return EditedMediaItem.Builder(MediaItem.fromUri(Uri.fromFile(path))).build()
    }

    /** Applies one gain envelope to every decoded PCM channel of the clipped sound. */
    private class GainEnvelope(
        private val volume: Double,
        private val durationMs: Long,
        private val fadeInMs: Long,
        private val fadeOutMs: Long,
    ) : BaseAudioProcessor() {
        private var positionFrames = 0L

        /** Media3 supplies signed 16-bit PCM to the graph used by this processor. */
        override fun onConfigure(inputAudioFormat: AudioFormat): AudioFormat {
            if (inputAudioFormat.encoding != C.ENCODING_PCM_16BIT) throw UnhandledAudioFormatException(inputAudioFormat)
            return inputAudioFormat
        }

        /** Starts the clip envelope again when Media3 initializes playback of this item. */
        override fun onFlush() {
            positionFrames = 0L
        }

        /** Scales each PCM frame with the clip-relative fades before the mixer sees it. */
        override fun queueInput(inputBuffer: ByteBuffer) {
            check(inputBuffer.remaining() % inputAudioFormat.bytesPerFrame == 0) { "Partial PCM frame in timeline" }
            val output = replaceOutputBuffer(inputBuffer.remaining())
            inputBuffer.order(ByteOrder.nativeOrder())
            while (inputBuffer.remaining() >= inputAudioFormat.bytesPerFrame) {
                val elapsedMs = positionFrames * 1_000.0 / inputAudioFormat.sampleRate
                val rise = if (fadeInMs > 0) (elapsedMs / fadeInMs).coerceIn(0.0, 1.0) else 1.0
                val remainingMs = durationMs - elapsedMs
                val fall = when {
                    remainingMs <= 0 -> 0.0
                    fadeOutMs > 0 -> (remainingMs / fadeOutMs).coerceAtMost(1.0)
                    else -> 1.0
                }
                val scale = minOf(rise, fall) * volume
                repeat(inputAudioFormat.channelCount) {
                    val sample = (inputBuffer.short * scale).roundToInt().coerceIn(Short.MIN_VALUE.toInt(), Short.MAX_VALUE.toInt())
                    output.putShort(sample.toShort())
                }
                positionFrames++
            }
            output.flip()
        }
    }
}
