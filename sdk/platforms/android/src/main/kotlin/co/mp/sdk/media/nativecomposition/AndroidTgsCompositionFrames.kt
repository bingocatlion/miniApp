package co.mp.sdk.media.nativecomposition

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import co.mp.sdk.media.nativecomposition.AndroidAppVideoComposition.Companion.unsupported
import com.airbnb.lottie.AsyncUpdates
import com.airbnb.lottie.LottieCompositionFactory
import com.airbnb.lottie.LottieDrawable
import com.airbnb.lottie.RenderMode
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.util.zip.GZIPInputStream
import kotlin.math.floor

/** Renders an actual TGS vector frame on demand, independently of the UI animation clock. */
internal class AndroidTgsCompositionFrames(
    source: File,
    width: Int,
    height: Int,
    private val sourceStartMs: Long,
    private val loop: Boolean,
) {
    private val sourceDurationMs: Double
    private val firstFrame: Double
    private val frameRate: Double
    private val normalizedFrameSpan: Double
    private val drawable: LottieDrawable
    private val pixels: Bitmap
    private val texture: Bitmap
    private val canvas: Canvas
    private val row: IntArray
    private var lastFrame: Double? = null

    init {
        val json = readSource(source)
        val metadata = JSONObject(json)
        firstFrame = metadata.optDouble("ip")
        val frameSpan = metadata.optDouble("op") - firstFrame
        frameRate = metadata.optDouble("fr")
        sourceDurationMs = frameSpan / frameRate * 1_000
        if (!firstFrame.isFinite() || !frameRate.isFinite() || frameRate <= 0 ||
            !sourceDurationMs.isFinite() || sourceDurationMs <= 0
        ) throw unsupported()
        val composition = LottieCompositionFactory.fromJsonStringSync(json, null).value ?: throw unsupported()
        normalizedFrameSpan = composition.durationFrames.toDouble()
        if (composition.images.isNotEmpty() || composition.bounds.isEmpty ||
            !normalizedFrameSpan.isFinite() || normalizedFrameSpan <= 0
        ) throw unsupported()
        drawable = LottieDrawable().apply {
            setAsyncUpdates(AsyncUpdates.DISABLED)
            setRenderMode(RenderMode.SOFTWARE)
            setComposition(composition)
            setBounds(0, 0, width, height)
        }
        pixels = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        texture = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888).apply { setPremultiplied(false) }
        canvas = Canvas(pixels)
        row = IntArray(width)
    }

    /** Samples the trimmed asset time, wrapping only when the track requests looping. */
    fun frameAt(localUs: Long): Bitmap {
        val elapsedMs = sourceStartMs.toDouble() + localUs / 1_000.0
        val frame = when {
            loop -> firstFrame + floor((elapsedMs % sourceDurationMs) / 1_000 * frameRate)
            elapsedMs < sourceDurationMs -> firstFrame + floor(elapsedMs / 1_000 * frameRate)
            else -> null
        }
        if (frame == lastFrame) return texture
        pixels.eraseColor(Color.TRANSPARENT)
        if (frame != null) {
            drawable.progress = ((frame - firstFrame) / normalizedFrameSpan).coerceIn(0.0, 1.0).toFloat()
            drawable.draw(canvas)
        }
        AndroidImageCompositionLayers.copyStraightAlpha(pixels, texture, row)
        lastFrame = frame
        return texture
    }

    companion object {
        private const val MAX_JSON_BYTES = 8 * 1_024 * 1_024

        /** Inflates the SDK-staged source with the native animation payload bound. */
        private fun readSource(source: File): String = try {
            source.inputStream().buffered().use { file ->
                GZIPInputStream(file).use { gzip ->
                    val output = ByteArrayOutputStream()
                    val buffer = ByteArray(8_192)
                    while (true) {
                        val read = gzip.read(buffer)
                        if (read < 0) break
                        if (read > MAX_JSON_BYTES - output.size()) throw unsupported()
                        output.write(buffer, 0, read)
                    }
                    output.toString(Charsets.UTF_8.name())
                }
            }
        } catch (_: IOException) {
            throw unsupported()
        }
    }
}
