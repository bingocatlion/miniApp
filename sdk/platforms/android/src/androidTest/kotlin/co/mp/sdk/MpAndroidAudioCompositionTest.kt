package co.mp.sdk

import android.content.Context
import android.media.MediaCodec
import android.media.MediaExtractor
import android.media.MediaFormat
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import co.mp.sdk.media.nativecomposition.MpAndroidPlatformMediaCompositionProcessor
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.TimeoutException
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.sin

@RunWith(AndroidJUnit4::class)
class MpAndroidAudioCompositionTest {
    private lateinit var context: Context
    private lateinit var folder: File

    @Before
    fun prepareWorkspace() {
        context = ApplicationProvider.getApplicationContext()
        folder = File(context.cacheDir, "mp-audio-timeline-${System.nanoTime()}")
        check(folder.mkdir())
    }

    @After
    fun removeWorkspace() {
        check(folder.deleteRecursively())
    }

    /** Decodes AAC to check trim, placement, gain, and both fades against the requested timeline. */
    @Test
    fun replacesSourceAudioWithTimedFadedSound() {
        val tone = File(folder, "tone.wav")
        writeTone(tone)
        val output = File(folder, "replace.mp4")
        val replacement = audioTrack("sound", tone, startMs = 120, sourceMs = 250, durationMs = 280)
            .put("mix", JSONObject().put("volume", 0.5).put("fade_in_ms", 80).put("fade_out_ms", 70))
        val peak = decodeAudio(export(output, "replace", replacement))
        assertPeak(peak, 30_000L..80_000L, 0..350)
        assertPeak(peak, 130_000L..145_000L, 300..1_700)
        assertPeak(peak, 220_000L..290_000L, 2_300..3_900)
        assertPeak(peak, 370_000L..389_000L, 350..1_650)
        assertPeak(peak, 450_000L..480_000L, 0..350)
    }

    /** Reopens the mixed AAC and measures three separate tones, including the original video sound. */
    @Test
    fun mixesOriginalAndOverlappingSoundsWithDifferentSampleRates() {
        val first = File(folder, "first.wav")
        val second = File(folder, "second.wav")
        writeTone(first, frequency = 550)
        writeTone(second, sampleRate = 44_100, frequency = 740, channels = 2)
        val left = audioTrack("first", first, startMs = 100, sourceMs = 240, durationMs = 300)
            .put("mix", JSONObject().put("volume", 0.45))
        val right = audioTrack("second", second, startMs = 210, sourceMs = 240, durationMs = 220)
            .put("mix", JSONObject().put("volume", 0.45))
        val early = 30_000L..80_000L
        val solo = 135_000L..185_000L
        val overlap = 260_000L..360_000L
        val late = 450_000L..490_000L
        for (fps in listOf(null, 29)) {
            val mixed = decodeAudio(export(File(folder, "mixed-$fps.mp4"), "mix", left, right, fps = fps))
            assertTone(mixed, early, 440, 800.0..3_000.0)
            assertTone(mixed, solo, 550, 1_650.0..3_500.0)
            assertTone(mixed, solo, 740, 0.0..350.0)
            assertTone(mixed, overlap, 440, 800.0..3_000.0)
            assertTone(mixed, overlap, 550, 1_650.0..3_500.0)
            assertTone(mixed, overlap, 740, 1_650.0..3_500.0)
            assertTone(mixed, late, 740, 0.0..350.0)
        }
        assertTrue(checkNotNull(folder.list()).none { it.startsWith(".mp-compose-") })
    }

    /** Confirms that timed-out jobs discard their generated silence as well as the muxed draft. */
    @Test
    fun timeoutClearsAudioTimelineWorkspace() {
        val tone = File(folder, "tone.wav")
        writeTone(tone)
        val output = File(folder, "unfinished.mp4")
        val replacement = audioTrack("sound", tone, startMs = 120, sourceMs = 250, durationMs = 280)
        try {
            export(output, "replace", replacement, timeoutSeconds = 0)
            throw AssertionError("Timed out composition returned success")
        } catch (_: TimeoutException) {
            assertTrue(!output.exists())
            assertTrue(checkNotNull(folder.list()).none { it.startsWith(".mp-compose-") })
        }
    }

    /** Sends the same trusted native envelope used after the SDK has staged authorized files. */
    private fun export(
        output: File, policy: String, vararg audio: JSONObject, timeoutSeconds: Long = 180, fps: Int? = null,
    ): File {
        val source = File(folder, "video.mp4")
        if (!source.exists()) {
            InstrumentationRegistry.getInstrumentation().context.assets.open("mp-transcode-hevc-aac.mp4").use { asset ->
                source.outputStream().use { asset.copyTo(it) }
            }
        }
        val canvas = JSONObject().put("width", 320).put("height", 240)
        val video = JSONObject().put("id", "base").put("kind", "video")
            .put("source", JSONObject().put("local_path", source.absolutePath))
            .put("time", JSONObject().put("source_start_ms", 50))
        val tracks = JSONArray().put(video).apply { audio.forEach { put(it) } }
        val options = JSONObject().put("resolution", canvas).put("audio_mix_policy", policy)
        if (fps != null) options.put("fps", fps)
        val request = JSONObject().put("op", "compose").put("options", JSONObject().put("app_session", true))
            .put("timeline", JSONObject().put("duration_ms", 500).put("canvas", canvas).put("tracks", tracks))
            .put("output", options)
        val envelope = JSONObject().put("request_json", request.toString())
            .put("task_id", "timeline-${output.nameWithoutExtension}").put("output_local_path", output.absolutePath)
        val processor = MpAndroidPlatformMediaCompositionProcessor(context, timeoutSeconds)
        val receipt = JSONObject(processor.composeMediaJson(envelope.toString()))
        assertEquals(output.absolutePath, receipt.getString("output_local_path"))
        return output
    }

    /** Specifies a distinct interval on the source and on the output timeline. */
    private fun audioTrack(id: String, source: File, startMs: Int, sourceMs: Int, durationMs: Int): JSONObject =
        JSONObject().put("id", id).put("kind", "audio").put("source", JSONObject().put("local_path", source.absolutePath))
            .put("time", JSONObject().put("start_ms", startMs).put("source_start_ms", sourceMs).put("duration_ms", durationMs))

    /** Writes a synthetic WAV whose tone starts only after the first 200 ms of source silence. */
    private fun writeTone(path: File, sampleRate: Int = 48_000, frequency: Int = 440, channels: Int = 1) {
        val frameSize = channels * Short.SIZE_BYTES
        val dataSize = sampleRate * frameSize
        val buffer = ByteBuffer.allocate(44 + dataSize).order(ByteOrder.LITTLE_ENDIAN)
        buffer.put("RIFF".toByteArray()).putInt(36 + dataSize).put("WAVEfmt ".toByteArray())
        buffer.putInt(16).putShort(1).putShort(channels.toShort()).putInt(sampleRate).putInt(sampleRate * frameSize)
        buffer.putShort(frameSize.toShort()).putShort(16)
        buffer.put("data".toByteArray()).putInt(dataSize)
        repeat(sampleRate) { index ->
            val value = if (index < sampleRate / 5) 0 else (6_000 * sin(2 * PI * frequency * index / sampleRate)).toInt()
            repeat(channels) { buffer.putShort(value.toShort()) }
        }
        path.writeBytes(buffer.array())
    }

    /** Decodes the single muxed AAC track and timestamps PCM at each sample frame. */
    private fun decodeAudio(file: File): List<Pair<Long, Int>> {
        val extractor = MediaExtractor()
        try {
            extractor.setDataSource(file.absolutePath)
            val audio = (0 until extractor.trackCount).filter {
                extractor.getTrackFormat(it).getString(MediaFormat.KEY_MIME)?.startsWith("audio/") == true
            }.single()
            extractor.selectTrack(audio)
            val format = extractor.getTrackFormat(audio)
            assertEquals(MediaFormat.MIMETYPE_AUDIO_AAC, format.getString(MediaFormat.KEY_MIME))
            val decoder = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_AUDIO_AAC)
            try {
                decoder.configure(format, null, null, 0)
                decoder.start()
                return readDecodedSamples(decoder, extractor, format)
            } finally {
                decoder.release()
            }
        } finally {
            extractor.release()
        }
    }

    /** Feeds encoded packets and records the first channel's signed PCM value per output frame. */
    private fun readDecodedSamples(decoder: MediaCodec, source: MediaExtractor, initial: MediaFormat): List<Pair<Long, Int>> {
        val samples = mutableListOf<Pair<Long, Int>>()
        val info = MediaCodec.BufferInfo()
        val deadline = System.nanoTime() + 10_000_000_000L
        var format = initial
        var inputEnded = false
        var outputEnded = false
        while (!outputEnded && System.nanoTime() < deadline) {
            if (!inputEnded) {
                val index = decoder.dequeueInputBuffer(2_000)
                if (index >= 0) {
                    val buffer = checkNotNull(decoder.getInputBuffer(index))
                    val size = source.readSampleData(buffer, 0)
                    if (size < 0) {
                        decoder.queueInputBuffer(index, 0, 0, 0, MediaCodec.BUFFER_FLAG_END_OF_STREAM)
                        inputEnded = true
                    } else {
                        decoder.queueInputBuffer(index, 0, size, source.sampleTime, 0)
                        source.advance()
                    }
                }
            }
            val emitted = decoder.dequeueOutputBuffer(info, 2_000)
            if (emitted == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) format = decoder.outputFormat
            if (emitted < 0) continue
            try {
                if (info.size > 0) {
                    val pcm = checkNotNull(decoder.getOutputBuffer(emitted)).order(ByteOrder.nativeOrder())
                    pcm.position(info.offset).limit(info.offset + info.size)
                    val channels = format.getInteger(MediaFormat.KEY_CHANNEL_COUNT)
                    val rate = format.getInteger(MediaFormat.KEY_SAMPLE_RATE)
                    var frame = 0L
                    while (pcm.remaining() >= channels * Short.SIZE_BYTES) {
                        val value = pcm.short.toInt()
                        pcm.position(pcm.position() + (channels - 1) * Short.SIZE_BYTES)
                        samples += (info.presentationTimeUs + frame * 1_000_000L / rate) to value
                        frame++
                    }
                }
                outputEnded = info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0
            } finally {
                decoder.releaseOutputBuffer(emitted, false)
            }
        }
        assertTrue("AAC decoding did not finish", outputEnded && samples.isNotEmpty())
        return samples
    }

    /** Compares sample peaks over one timeline interval while allowing AAC codec rounding. */
    private fun assertPeak(samples: List<Pair<Long, Int>>, times: LongRange, expected: IntRange) {
        val maximum = samples.filter { it.first in times }.maxOfOrNull { abs(it.second) } ?: 0
        assertTrue("Peak over $times µs was $maximum, expected $expected", maximum in expected)
    }

    /** Separates a named sine wave from the other frequencies in a mixed AAC buffer. */
    private fun assertTone(samples: List<Pair<Long, Int>>, times: LongRange, hz: Int, expected: ClosedFloatingPointRange<Double>) {
        val window = samples.filter { it.first in times }
        assertTrue("Missing decoded PCM over $times µs", window.isNotEmpty())
        var real = 0.0
        var imaginary = 0.0
        for ((time, value) in window) {
            val phase = 2 * PI * hz * time / 1_000_000
            real += cos(phase) * value
            imaginary += sin(phase) * value
        }
        val amplitude = 2 * hypot(real, imaginary) / window.size
        assertTrue("$hz Hz amplitude over $times µs was $amplitude, expected $expected", amplitude in expected)
    }
}
