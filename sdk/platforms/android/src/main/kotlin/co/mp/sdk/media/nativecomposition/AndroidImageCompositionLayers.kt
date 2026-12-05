package co.mp.sdk.media.nativecomposition

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.os.Build
import android.util.Log
import androidx.annotation.OptIn
import androidx.annotation.RequiresApi
import androidx.media3.common.util.Size
import androidx.media3.common.util.UnstableApi
import androidx.media3.effect.BitmapOverlay
import androidx.media3.effect.OverlayEffect
import androidx.media3.effect.OverlaySettings
import androidx.media3.effect.TextureOverlay
import co.mp.sdk.media.nativecomposition.AndroidAppVideoComposition.Companion.unsupported
import com.google.common.collect.ImmutableList
import org.json.JSONObject
import java.io.File
import java.io.IOException
import kotlin.math.roundToInt

/** Places visual tracks over the fitted output canvas on the Media3 render thread. */
@OptIn(UnstableApi::class)
internal object AndroidImageCompositionLayers {
    private const val TAG = "MpAndroidComposition"
    // OpenGL ES guarantees eight fragment samplers, including the base video sampler.
    private const val OVERLAYS_PER_PASS = 7

    /** Prepares GPU texture overlays in ascending z-order, preserving input order when levels tie. */
    fun effects(tracks: List<JSONObject>, width: Int, height: Int, durationUs: Long): List<OverlayEffect> {
        if (tracks.isEmpty()) return emptyList()
        Log.d(TAG, "Preparing ${tracks.size} overlay tracks for ${width}x$height ($durationUs us)")
        val overlays = tracks.map { ImageLayer(it, width, height, durationUs) }.sortedBy { it.zIndex }
        return overlays.chunked(OVERLAYS_PER_PASS).map { OverlayEffect(ImmutableList.copyOf<TextureOverlay>(it)) }.also {
            Log.d(TAG, "Prepared ${overlays.size} overlay tracks in ${it.size} effect passes")
        }
    }

    /** Holds the prepared texture and gates its opacity by output presentation time. */
    private class ImageLayer(track: JSONObject, width: Int, height: Int, durationUs: Long) : BitmapOverlay() {
        private val anchor: Point
        private val widthFraction: Double
        private val heightFraction: Double
        private val base: Pose
        private val keyframes: List<Keyframe>
        private val startUs: Long
        private val endUs: Long
        private val textureWidth: Int
        private val textureHeight: Int
        private val frameAt: (Long) -> Bitmap
        val zIndex: Long
        private lateinit var canvas: Size

        init {
            val transform = track.optJSONObject("transform") ?: throw unsupported()
            val dimensions = transform.optJSONObject("size") ?: throw unsupported()
            anchor = transform.optJSONObject("anchor")?.let(::point) ?: Point(0.5, 0.5)
            widthFraction = dimensions.optDouble("width")
            heightFraction = dimensions.optDouble("height")
            zIndex = transform.optLong("z_index", 0)
            if (transform.optString("coordinate_space", "normalized") != "normalized" ||
                !positiveUnit(widthFraction) || !positiveUnit(heightFraction)
            ) throw unsupported()
            base = Pose.read(transform)
            keyframes = keyframes(track, base)
            val time = track.optJSONObject("time") ?: JSONObject()
            val start = time.optLong("start_ms", 0)
            val sourceStartMs = time.optLong("source_start_ms", 0)
            if (start !in 0 until durationUs / 1_000 || sourceStartMs < 0) throw unsupported()
            startUs = start * 1_000
            val remaining = (durationUs - startUs) / 1_000
            val duration = time.optLong("duration_ms", remaining).coerceAtMost(remaining)
            if (duration <= 0) throw unsupported()
            endUs = startUs + duration * 1_000
            textureWidth = (width * widthFraction).roundToInt().coerceAtLeast(1)
            textureHeight = (height * heightFraction).roundToInt().coerceAtLeast(1)
            val source = track.optJSONObject("source") ?: throw unsupported()
            val path = source.optString("local_path").takeIf(String::isNotEmpty) ?: throw unsupported()
            val file = File(path)
            val kind = track.getString("kind")
            val render = track.optJSONObject("render") ?: JSONObject()
            if (kind == "tgs" || kind == "webm") {
                val background = render.optString("background").trim().ifEmpty { "transparent" }
                if (!background.equals("transparent", ignoreCase = true)) {
                    throw unsupported()
                }
            }
            val loops = render.opt("loop") as? Boolean ?: true
            frameAt = when (kind) {
                "tgs" -> AndroidTgsCompositionFrames(file, textureWidth, textureHeight, sourceStartMs, loops)::frameAt
                "webm" -> AndroidWebMCompositionFrames(file, source.optJSONObject("webm_frames"), sourceStartMs, loops) {
                    frame -> decode(frame, textureWidth, textureHeight)
                }::frameAt
                else -> decode(file, textureWidth, textureHeight).let { bitmap -> { _: Long -> bitmap } }
            }
        }

        /** Uses the post-fit video size supplied by Media3. */
        override fun configure(videoSize: Size) {
            canvas = videoSize
        }

        /** Selects source pixels by track-local time and reuses the current texture when possible. */
        override fun getBitmap(presentationTimeUs: Long): Bitmap =
            frameAt(if (presentationTimeUs in startUs until endUs) presentationTimeUs - startUs else 0L)

        /** Converts the timeline's top-left anchors and clockwise angle to GL coordinates. */
        override fun getOverlaySettings(presentationTimeUs: Long): OverlaySettings {
            if (presentationTimeUs !in startUs until endUs) return hidden
            val pose = sample((presentationTimeUs - startUs) / 1_000.0)
            return OverlaySettings.Builder()
                .setBackgroundFrameAnchor(toNdc(pose.center.x), -toNdc(pose.center.y))
                .setOverlayFrameAnchor(toNdc(anchor.x), -toNdc(anchor.y))
                .setScale((pose.scale * widthFraction * canvas.width / textureWidth).toFloat(),
                    (pose.scale * heightFraction * canvas.height / textureHeight).toFloat())
                .setRotationDegrees((-(pose.rotation % 360)).toFloat())
                .setAlphaScale(pose.opacity.toFloat())
                .build()
        }

        /** Applies the leading keyframe's interpolation and holds the two end poses. */
        private fun sample(localTimeMs: Double): Pose {
            val first = keyframes.firstOrNull() ?: return base
            if (localTimeMs <= first.atMs) return first.pose
            for (index in 1 until keyframes.size) {
                val right = keyframes[index]
                if (localTimeMs <= right.atMs) {
                    val left = keyframes[index - 1]
                    if (left.hold) return left.pose
                    val fraction = (localTimeMs - left.atMs) / (right.atMs - left.atMs)
                    return left.pose.interpolate(right.pose, fraction)
                }
            }
            return keyframes.last().pose
        }
    }

    private val hidden = OverlaySettings.Builder().setAlphaScale(0f).build()

    /** Holds the animatable fields, preserving the base defaults when a keyframe omits a field. */
    private data class Pose(val center: Point, val scale: Double, val rotation: Double, val opacity: Double) {
        /** Interpolates angles as scalars so direction and turns follow the timeline. */
        fun interpolate(other: Pose, fraction: Double): Pose {
            fun lerp(from: Double, to: Double) = (1 - fraction) * from + fraction * to
            return Pose(Point(lerp(center.x, other.center.x), lerp(center.y, other.center.y)),
                lerp(scale, other.scale), lerp(rotation, other.rotation), lerp(opacity, other.opacity))
        }

        companion object {
            /** Validates one resolved pose in the same normalized geometry used by the core. */
            fun read(json: JSONObject, fallback: Pose? = null): Pose {
                val center = if (json.has("center")) point(json.optJSONObject("center") ?: throw unsupported())
                    else fallback?.center ?: throw unsupported()
                val scale = json.optDouble("scale", fallback?.scale ?: 1.0)
                val rotation = json.optDouble("rotation_deg", fallback?.rotation ?: 0.0)
                val opacity = json.optDouble("opacity", fallback?.opacity ?: 1.0)
                if (scale !in 0.0..16.0 || scale == 0.0 || !rotation.isFinite() || opacity !in 0.0..1.0) {
                    throw unsupported()
                }
                return Pose(center, scale, rotation, opacity)
            }
        }
    }

    private data class Keyframe(val atMs: Long, val pose: Pose, val hold: Boolean)

    /** Validates strictly increasing track-relative times and resolves authored poses once. */
    private fun keyframes(track: JSONObject, base: Pose): List<Keyframe> {
        if (!track.has("keyframes")) return emptyList()
        val entries = track.optJSONArray("keyframes") ?: throw unsupported()
        return buildList {
            for (index in 0 until entries.length()) {
                val entry = entries.optJSONObject(index) ?: throw unsupported()
                val atMs = if (entry.has("at_ms")) entry.optLong("at_ms", -1) else entry.optLong("time_ms", -1)
                val interpolation = entry.optString("interpolation").trim().lowercase()
                if (atMs <= (lastOrNull()?.atMs ?: -1) || interpolation !in setOf("", "linear", "hold")) {
                    throw unsupported()
                }
                add(Keyframe(atMs, Pose.read(entry, base), interpolation == "hold"))
            }
        }
    }

    /** Reads a finite normalized point shared by overlay placement and the image anchor. */
    private fun point(json: JSONObject): Point {
        val x = json.optDouble("x")
        val y = json.optDouble("y")
        if (x !in 0.0..1.0 || y !in 0.0..1.0) throw unsupported()
        return Point(x, y)
    }

    private data class Point(val x: Double, val y: Double)

    /** Checks normalized dimensions, which must be nonzero. */
    private fun positiveUnit(value: Double): Boolean = value > 0 && value <= 1

    /** Maps one normalized coordinate into the unit square used by the shader. */
    private fun toNdc(value: Double): Float = (2 * value - 1).toFloat()

    /** Decodes a sized ARGB texture and provides straight alpha for Media3's blend shader. */
    private fun decode(file: File, width: Int, height: Int): Bitmap {
        val scaled = try {
            if (Build.VERSION.SDK_INT >= 28) decodeModern(file, width, height) else decodeLegacy(file, width, height)
        } catch (_: IOException) {
            throw unsupported()
        }
        if (!scaled.isPremultiplied || !scaled.hasAlpha()) return scaled
        return Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888).apply {
            setPremultiplied(false)
            copyStraightAlpha(scaled, this, IntArray(width))
            scaled.recycle()
        }
    }

    /** Reads the Canvas pixels as straight-alpha RGBA for Media3's blend shader. */
    fun copyStraightAlpha(source: Bitmap, texture: Bitmap, row: IntArray) {
        val width = source.width
        for (y in 0 until source.height) {
            source.getPixels(row, 0, width, 0, y, width, 1)
            texture.setPixels(row, 0, width, 0, y, width, 1)
        }
    }

    /** Rejects animated inputs before asking Android for a software bitmap at the track size. */
    @RequiresApi(28)
    private fun decodeModern(file: File, width: Int, height: Int): Bitmap =
        ImageDecoder.decodeBitmap(ImageDecoder.createSource(file)) { decoder, info, _ ->
            if (info.isAnimated) throw unsupported()
            decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            decoder.setTargetSize(width, height)
        }

    /** Uses a sampled decode to bound memory on older Android API levels. */
    private fun decodeLegacy(file: File, width: Int, height: Int): Bitmap {
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.path, options)
        if (options.outWidth <= 0 || options.outHeight <= 0 || options.outMimeType == "image/gif") throw unsupported()
        val sample = maxOf(options.outWidth / width, options.outHeight / height, 1)
        options.inSampleSize = Integer.highestOneBit(sample)
        options.inJustDecodeBounds = false
        val image = BitmapFactory.decodeFile(file.path, options) ?: throw unsupported()
        val resized = Bitmap.createScaledBitmap(image, width, height, true)
        if (resized !== image) image.recycle()
        return resized
    }
}
