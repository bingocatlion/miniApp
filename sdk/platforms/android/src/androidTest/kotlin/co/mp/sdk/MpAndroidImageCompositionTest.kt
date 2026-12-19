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
import java.util.zip.GZIPOutputStream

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

    /** Reports visual tracks for app sessions, while preserving legacy capability discovery. */
    @Test
    fun reportsApplicationImageTracks() {
        val capabilities = JSONObject(MpAndroidPlatformMediaCompositionProcessor(context).probeCompositionCapabilitiesJson())
        val app = capabilities.getJSONObject("app_session")
        assertEquals("[\"video\",\"audio\",\"image\",\"tgs\",\"webm\"]", app.getJSONArray("tracks").toString())
        assertEquals("sdk_png_v1", app.optString("webm_frame_source"))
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

    /** Verifies native TGS pixels, trim, loop, transparency and the surrounding output timeline. */
    @Test
    fun rendersTgsFramesWithTrimAndLoop() {
        val sticker = makeTgs()
        val once = overlay("once", sticker, 35, 225, 0.28, 1.0, 1).put("kind", "tgs")
            .put("render", JSONObject().put("loop", false).put("background", "transparent"))
        once.getJSONObject("time").put("source_start_ms", 110)
        val looping = overlay("loop", sticker, 35, 225, 0.28, 1.0, 0).put("kind", "tgs")
        looping.getJSONObject("transform").put("center", point(0.68, 0.15))
        looping.getJSONObject("time").put("source_start_ms", 110)
        val output = export(350, once, looping)
        val reader = MediaMetadataRetriever()
        try {
            reader.setDataSource(output.absolutePath)
            assertTrue("The sticker is hidden before its timeline start", Color.green(colorAt(reader, 0)) < 30)
            assertTrue("The offset starts the non-looping sticker on a green picture", Color.green(colorAt(reader, 66)) > 180)
            assertTrue("The loop has the same independent source offset", Color.green(colorAt(reader, 66, x = 163)) > 180)
            val clearPixel = colorAt(reader, 66, x = 42)
            assertTrue("Pixels outside the sticker vector remain transparent",
                Color.red(clearPixel) < 30 && Color.green(clearPixel) < 30 && Color.blue(clearPixel) < 30)
            val finished = colorAt(reader, 133)
            assertTrue("The non-looping track disappears at the end of its source",
                Color.red(finished) < 30 && Color.green(finished) < 30)
            assertTrue("The looping track restarts from its red frame", Color.red(colorAt(reader, 133, x = 163)) > 195)
            assertTrue("The looping track advances to green again", Color.green(colorAt(reader, 233, x = 163)) > 180)
            assertTrue("The looping track also respects the timeline end", Color.green(colorAt(reader, 266, x = 163)) < 30)
        } finally {
            reader.release()
        }
    }

    /** Reads actual exported pixels on the WebM frame clock after a trim and loop. */
    @Test
    fun rendersPreparedWebmAtVariablePresentationTimes() {
        val webm = File(folder, "staged.webm").apply {
            writeBytes(byteArrayOf(0x1a, 0x45, 0xdf.toByte(), 0xa3.toByte()))
        }
        val prepared = JSONArray()
            .put(JSONObject().put("at_us", 0).put("local_path", image("frame-red", Color.RED).absolutePath))
            .put(JSONObject().put("at_us", 70_000).put(
                "local_path", image("frame-green", Color.GREEN, Color.argb(128, 0, 255, 0)).absolutePath,
            ))
            .put(JSONObject().put("at_us", 185_000).put("local_path", image("frame-blue", Color.BLUE).absolutePath))
        val manifest = JSONObject().put("duration_us", 217_000).put("frames", prepared)

        /** Places one playback mode in the letterbox region of the output. */
        fun webmTrack(id: String, x: Double, loops: Boolean) =
            overlay(id, webm, 35, 225, 0.28, 1.0, 0).put("kind", "webm").apply {
                getJSONObject("source").put("webm_frames", manifest)
                getJSONObject("time").put("source_start_ms", 40)
                getJSONObject("transform").put("center", point(x, 0.15))
                put("render", JSONObject().put("loop", loops).put("background", "transparent"))
            }

        val output = export(350, webmTrack("once", 0.3, false), webmTrack("loop", 0.68, true))
        val reader = MediaMetadataRetriever()
        try {
            reader.setDataSource(output.absolutePath)
            assertTrue("The track starts after the first output frame", Color.red(colorAt(reader, 0)) < 30)
            val advanced = colorAt(reader, 66)
            assertTrue("A 71 ms source timestamp selects the green frame", Color.green(advanced) > 185)
            val alpha = Color.green(colorAt(reader, 133, y = 30))
            assertTrue("The green frame's translucent stripe blends only once ($alpha)", alpha in 65..185)
            assertTrue("The second frame spans the interval before 185 ms", Color.green(colorAt(reader, 166)) > 185)
            assertTrue("The next timestamp selects the blue frame", Color.blue(colorAt(reader, 200)) > 185)
            val ended = colorAt(reader, 233)
            assertTrue("The single play ends at the asset duration", Color.red(ended) < 35 && Color.blue(ended) < 35)
            assertTrue("The looping track wraps to its red frame", Color.red(colorAt(reader, 233, x = 163)) > 185)
            assertTrue("The output timeline also ends the loop", Color.red(colorAt(reader, 266, x = 163)) < 35)
        } finally {
            reader.release()
        }
    }

    /** Keeps a WebM frame path inside the staged source directory and leaves failures unpublished. */
    @Test
    fun rejectsPreparedWebmFrameOutsideTheStagedSourceDirectory() {
        val inputs = File(folder, "inputs").apply { check(mkdir()) }
        val webm = File(inputs, "staged.webm").apply {
            writeBytes(byteArrayOf(0x1a, 0x45, 0xdf.toByte(), 0xa3.toByte()))
        }
        val outside = image("outside-inputs", Color.RED)
        val frames = JSONArray().put(JSONObject().put("at_us", 0).put("local_path", outside.absolutePath))
        val track = overlay("escaped-frame", webm, 0, 100, 0.28, 1.0, 0).put("kind", "webm")
        track.getJSONObject("source")
            .put("webm_frames", JSONObject().put("duration_us", 100_000).put("frames", frames))

        try {
            export(350, track)
            throw AssertionError("WebM frame outside SDK staging returned success")
        } catch (error: SdkException.FileOperationException) {
            assertEquals(9016, error.failure.code)
        }
        assertTrue(!File(folder, "output.mp4").exists())
        assertTrue(checkNotNull(folder.list()).none { it.startsWith(".mp-compose-") })
    }

    /** Rejects a malformed compressed source without publishing or leaving a draft. */
    @Test
    fun rejectsMalformedTgsWithoutPublishingVideo() {
        val corrupt = File(folder, "corrupt.tgs").apply { writeText("not a gzip sticker") }
        val track = overlay("bad", corrupt, 0, 100, 0.28, 1.0, 0).put("kind", "tgs")
        try {
            export(350, track)
            throw AssertionError("Malformed TGS returned success")
        } catch (error: SdkException.FileOperationException) {
            assertEquals(9016, error.failure.code)
        }
        assertTrue(!File(folder, "output.mp4").exists())
        assertTrue(checkNotNull(folder.list()).none { it.startsWith(".mp-compose-") })
    }

    /** Creates an original gzip Lottie sticker with two colored vector frames over a transparent background. */
    private fun makeTgs(): File {
        fun layer(index: Int, start: Int, end: Int, rgb: String): String = """
            {"ddd":0,"ind":$index,"ty":4,"nm":"disc-$index","sr":1,"ip":$start,"op":$end,"st":0,"bm":0,
             "ks":{"o":{"a":0,"k":100},"r":{"a":0,"k":0},"p":{"a":0,"k":[0,0,0]},
                   "a":{"a":0,"k":[0,0,0]},"s":{"a":0,"k":[100,100,100]}},
             "shapes":[{"ty":"el","d":1,"p":{"a":0,"k":[256,256]},"s":{"a":0,"k":[320,320]}},
                       {"ty":"fl","c":{"a":0,"k":[$rgb,1]},"o":{"a":0,"k":100},"r":1}]}
        """.trimIndent()
        val json = """
            {"v":"5.7.0","tgs":1,"fr":60,"ip":0,"op":12,"w":512,"h":512,"assets":[],
             "layers":[${layer(1, 0, 6, "1,0,0")},${layer(2, 6, 12, "0,1,0")}]}
        """.trimIndent()
        return File(folder, "sample.tgs").apply {
            GZIPOutputStream(outputStream()).use { it.write(json.toByteArray(Charsets.UTF_8)) }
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
