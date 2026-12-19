package co.mp.sdk.media.nativecomposition

import android.graphics.Bitmap
import co.mp.sdk.media.nativecomposition.AndroidAppVideoComposition.Companion.unsupported
import org.json.JSONObject
import java.io.File
import java.io.IOException

/** Samples prepared WebM frames on the Media3 render thread using the original presentation clock. */
internal class AndroidWebMCompositionFrames(
    input: File,
    manifest: JSONObject?,
    sourceStartMs: Long,
    private val loop: Boolean,
    private val decode: (File) -> Bitmap,
) {
    private val durationUs: Long
    private val frames: List<Frame>
    private val offsetUs: Long
    private val transparent by lazy { Bitmap.createBitmap(1, 1, Bitmap.Config.ARGB_8888) }
    private var cached: Pair<Int, Bitmap>? = null

    init {
        val metadata = manifest ?: throw unsupported()
        durationUs = metadata.optLong("duration_us", -1)
        if (durationUs <= 0 || sourceStartMs !in 0..Long.MAX_VALUE / 1_000) throw unsupported()
        val records = metadata.optJSONArray("frames") ?: throw unsupported()
        val parent = canonical(input).parentFile ?: throw unsupported()
        val directory = parent.path.trimEnd(File.separatorChar) + File.separator
        var previous = -1L
        frames = List(records.length()) { index ->
            val record = records.optJSONObject(index) ?: throw unsupported()
            val time = record.optLong("at_us", -1)
            val file = File(record.optString("local_path"))
            if (time <= previous || time >= durationUs || !file.isAbsolute) throw unsupported()
            val resolved = canonical(file)
            if (!resolved.path.startsWith(directory) || resolved.extension != "png") throw unsupported()
            previous = time
            Frame(time, resolved)
        }
        if (frames.firstOrNull()?.atUs != 0L) throw unsupported()
        val startUs = sourceStartMs * 1_000
        offsetUs = if (loop) startUs % durationUs else startUs
    }

    /** Combines the source offset and track time without overflowing a microsecond timestamp. */
    private fun sourceTime(localUs: Long): Long? {
        val local = if (loop) localUs % durationUs else localUs
        val untilEnd = durationUs - offsetUs
        return when {
            local < untilEnd -> offsetUs + local
            loop -> local - untilEnd
            else -> null
        }
    }

    /** Retains the last decoded texture and returns a transparent pixel when a single play ends. */
    fun frameAt(localUs: Long): Bitmap {
        val time = sourceTime(localUs) ?: return transparent
        var lower = 0
        var upper = frames.size
        while (lower + 1 < upper) {
            val middle = lower + (upper - lower) / 2
            if (frames[middle].atUs <= time) lower = middle else upper = middle
        }
        cached?.takeIf { it.first == lower }?.let { return it.second }
        return decode(frames[lower].file).also { cached = lower to it }
    }

    private data class Frame(val atUs: Long, val file: File)

    /** Resolves symbolic links before testing whether a frame belongs to SDK staging. */
    private fun canonical(file: File): File = try {
        file.canonicalFile
    } catch (_: IOException) {
        throw unsupported()
    }
}
