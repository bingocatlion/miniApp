package co.mp.sdk

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.PorterDuff
import android.graphics.PorterDuffXfermode
import android.media.MediaExtractor
import android.media.MediaFormat
import android.media.MediaMetadataRetriever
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

@RunWith(AndroidJUnit4::class)
class MpAndroidImageCompositionTest {
    private lateinit var context: Context
    private lateinit var folder: File

    /** Gives each export its own private input and output paths. */
    @Before
    fun prepareWorkspace() {
        context = ApplicationProvider.getApplicationContext()
        folder = File(context.cacheDir, "mp-image-timeline-${System.nanoTime()}")
        check(folder.mkdir())
    }

    /** Reclaims the temporary fixture and export after each test. */
    @After
    fun removeWorkspace() {
        check(folder.deleteRecursively())
    }

    /** Samples the actual portrait export before, during and after two stacked image tracks. */
    @Test
    fun rendersTimedImageLayersInZOrder() {
        val red = image("red", Color.RED, topStripe = Color.argb(128, 0, 255, 0))
        val blue = image("blue", Color.BLUE)
        val layers = listOf(overlay("front", blue, 108, 57, 0.16, 0.5, 9)) +
            List(6) { index -> overlay("hidden-$index", blue, 48, 160, 0.16, 0.0, index + 3) } +
            listOf(overlay("back", red, 48, 160, 0.28, 1.0, 2))
        val output = export(350, *layers.toTypedArray())
        val reader = MediaMetadataRetriever()
        try {
            reader.setDataSource(output.absolutePath)
            val times = frameTimes(output)
            assertTrue("Expected a decoded sample after the layer ends, frames=$times", times.any { it in 232_000..234_000 })
            val before = colorAt(reader, 0)
            assertTrue("The output is dark before the layer starts", Color.red(before) < 30)
            val back = colorAt(reader, 66)
            assertTrue("The rear layer is visible at the requested time", Color.red(back) > 195)
            val stripe = Color.green(colorAt(reader, 66, y = 30))
            assertTrue("The PNG's translucent stripe is upright and partially blended ($stripe)", stripe in 90..210)
            assertTrue(Color.red(colorAt(reader, 66, y = 63)) > 195)
            val combined = colorAt(reader, 133)
            assertTrue("The foreground is blended over red ($combined)", Color.red(combined) > 80)
            assertTrue("The foreground is blended over red ($combined)", Color.blue(combined) > 75)
            assertTrue("The foreground overlies only the central area", Color.red(colorAt(reader, 133, x = 99)) > 195)
            val afterFront = colorAt(reader, 200)
            assertTrue(Color.red(afterFront) > 195 && Color.blue(afterFront) < 30)
            val last = Color.red(colorAt(reader, 233))
            assertTrue("The rear layer ends before 233 ms (red=$last)", last < 30)
        } finally {
            reader.release()
        }
    }

    /** Reports image and audio tracks for app sessions, while preserving legacy capability discovery. */
    @Test
    fun reportsApplicationImageTracks() {
        val capabilities = JSONObject(MpAndroidPlatformMediaCompositionProcessor(context).probeCompositionCapabilitiesJson())
        val app = capabilities.getJSONObject("app_session")
        assertEquals("[\"video\",\"audio\",\"image\"]", app.getJSONArray("tracks").toString())
        assertEquals("[\"linear\",\"hold\"]", app.getJSONArray("image_keyframe_interpolation").toString())
        assertEquals("[\"video\"]", capabilities.getJSONArray("tracks").toString())
    }

    /** Samples linear movement and opacity, followed by a hold, scale and rotation. */
    @Test
    fun animatesImageKeyframesOnTheTrackClock() {
        val still = overlay("motion", image("moving", Color.RED), 35, 185, 0.24, 1.0, 0)
        still.getJSONObject("transform").put("center", point(0.15, 0.15))
            .put("size", JSONObject().put("width", 0.24).put("height", 0.05))
        still.put("keyframes", JSONArray()
            .put(JSONObject().put("at_ms", 0).put("opacity", 0.2))
            .put(JSONObject().put("time_ms", 70).put("center", point(0.45, 0.15)).put("interpolation", "hold"))
            .put(JSONObject().put("at_ms", 145).put("center", point(0.75, 0.15))
                .put("rotation_deg", 90).put("scale", 1.4)))
        val output = export(350, still)
        val reader = MediaMetadataRetriever()
        try {
            reader.setDataSource(output.absolutePath)
            val moving = Color.red(colorAt(reader, 66, x = 68))
            assertTrue("Linear movement with interpolated opacity ($moving)", moving in 95..220)
            assertTrue(Color.red(colorAt(reader, 66, x = 112)) < 30)
            assertTrue(Color.red(colorAt(reader, 133, x = 108)) > 195)
            assertTrue(Color.red(colorAt(reader, 133, x = 147)) < 30)
            assertTrue("The final layer is rotated and scaled", Color.red(colorAt(reader, 200, x = 180, y = 80)) > 195)
            assertTrue(Color.red(colorAt(reader, 200, x = 202)) < 30)
            assertTrue(Color.red(colorAt(reader, 233, x = 180)) < 30)
        } finally {
            reader.release()
        }
    }

    /** Lists the real output presentation timestamps to verify the requested frame exists. */
    private fun frameTimes(file: File): List<Long> {
        val extractor = MediaExtractor()
        try {
            extractor.setDataSource(file.absolutePath)
            val video = (0 until extractor.trackCount).single {
                extractor.getTrackFormat(it).getString(MediaFormat.KEY_MIME)?.startsWith("video/") == true
            }
            extractor.selectTrack(video)
            return buildList {
                while (extractor.sampleTime >= 0) {
                    add(extractor.sampleTime)
                    extractor.advance()
                }
            }.sorted()
        } finally {
            extractor.release()
        }
    }

    /** Stores an original PNG with an optional translucent stripe at its top. */
    private fun image(name: String, color: Int, topStripe: Int? = null): File {
        val bitmap = Bitmap.createBitmap(32, 32, Bitmap.Config.ARGB_8888)
        try {
            bitmap.eraseColor(color)
            if (topStripe != null) {
                val paint = Paint().apply {
                    this.color = topStripe
                    xfermode = PorterDuffXfermode(PorterDuff.Mode.SRC)
                }
                Canvas(bitmap).drawRect(0f, 0f, 32f, 8f, paint)
            }
            return File(folder, "$name.png").apply {
                outputStream().use { check(bitmap.compress(Bitmap.CompressFormat.PNG, 100, it)) }
            }
        } finally {
            bitmap.recycle()
        }
    }

    /** Describes a normalized overlay whose center lies in the output's top letterbox area. */
    private fun overlay(id: String, file: File, start: Long, duration: Long, size: Double, opacity: Double, z: Int): JSONObject =
        JSONObject().put("id", id).put("kind", "image")
            .put("source", JSONObject().put("local_path", file.absolutePath))
            .put("time", JSONObject().put("start_ms", start).put("duration_ms", duration))
            .put("transform", JSONObject().put("center", point(0.3, 0.15))
                .put("size", JSONObject().put("width", size).put("height", size * 0.5))
                .put("z_index", z).put("opacity", opacity))

    /** Encodes a normalized point using the bridge field names. */
    private fun point(x: Double, y: Double): JSONObject = JSONObject().put("x", x).put("y", y)

    /** Invokes the real application renderer with an offset primary video and private staged paths. */
    private fun export(durationMs: Long, vararg images: JSONObject): File {
        val source = File(folder, "base.mp4")
        InstrumentationRegistry.getInstrumentation().context.assets.open("mp-transcode-hevc-aac.mp4").use { input ->
            source.outputStream().use { output -> input.copyTo(output) }
        }
        val base = JSONObject().put("id", "base").put("kind", "video")
            .put("source", JSONObject().put("local_path", source.absolutePath))
            .put("time", JSONObject().put("source_start_ms", 200))
        val tracks = JSONArray().put(base)
        images.forEach(tracks::put)
        val canvas = JSONObject().put("width", 240).put("height", 320)
        val request = JSONObject().put("options", JSONObject().put("app_session", true))
            .put("timeline", JSONObject().put("duration_ms", durationMs).put("canvas", canvas).put("tracks", tracks))
            .put("output", JSONObject().put("resolution", canvas).put("audio_codec", "none"))
        val result = File(folder, "output.mp4")
        val envelope = JSONObject().put("task_id", "test-image-layers").put("request_json", request.toString())
            .put("output_local_path", result.absolutePath)
        MpAndroidPlatformMediaCompositionProcessor(context).composeMediaJson(envelope.toString())
        return result
    }

    /** Decodes a displayed video frame and samples one RGB pixel at the requested time. */
    private fun colorAt(reader: MediaMetadataRetriever, timeMs: Long, x: Int = 72, y: Int = 48): Int {
        val frame = checkNotNull(reader.getFrameAtTime(timeMs * 1_000, MediaMetadataRetriever.OPTION_CLOSEST))
        try {
            assertEquals(240, frame.width)
            assertEquals(320, frame.height)
            return frame.getPixel(x, y)
        } finally {
            frame.recycle()
        }
    }
}
