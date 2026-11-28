package co.mp.sdk.animation

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.LruCache
import android.view.Choreographer
import co.mp.sdk.FileManager
import java.io.Closeable
import java.io.File
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive

class MpWebmEmojiPlayerController : Closeable {
    var onFrame: ((Bitmap, Int) -> Unit)? = null
    var onStatusChanged: ((String) -> Unit)? = null

    private val frameListeners = CopyOnWriteArrayList<(Bitmap, Int) -> Unit>()
    private var sequence: MpWebmEmojiFrameSequence? = null
    private var visible = false
    private var playing = false
    private var frameCallback: Choreographer.FrameCallback? = null
    private var currentFrameIndex = 0
    private var accumulatedMs = 0L
    private var lastFrameNanos = 0L
    private var loadGeneration = 0L

    fun addFrameListener(listener: (Bitmap, Int) -> Unit): Closeable {
        frameListeners.add(listener)
        return Closeable { frameListeners.remove(listener) }
    }

    fun loadFrameSequence(manifestJson: String, autoplay: Boolean = false): MpWebmEmojiFrameSequence {
        loadGeneration += 1
        return installFrameSequence(manifestJson, autoplay)
    }

    /** Installs a manifest after the caller has verified its load generation. */
    private fun installFrameSequence(manifestJson: String, autoplay: Boolean): MpWebmEmojiFrameSequence {
        playing = false
        frameCallback?.let { Choreographer.getInstance().removeFrameCallback(it) }
        frameCallback = null
        sequence = null
        currentFrameIndex = 0
        accumulatedMs = 0L
        lastFrameNanos = 0L

        val parsed = MpWebmEmojiFrameSequence.fromJson(manifestJson)
        require(parsed.frames.isNotEmpty()) { "WebM frame sequence is empty" }
        sequence = parsed
        renderCurrentFrameOrThrow()
        status("Loaded WebM ${parsed.format} frame sequence: ${parsed.frameRecords.size} frames")
        if (autoplay) play()
        return parsed
    }

    /** Awaits native decoding before updating playback on the calling UI dispatcher. */
    suspend fun loadFromFileManager(
        fileManager: FileManager,
        fileId: String,
        maxFrames: UInt = 120u,
        fallbackFrameIntervalMs: UInt = 33u,
        autoplay: Boolean = false,
    ): MpWebmEmojiFrameSequence {
        val generation = ++loadGeneration
        requireWebmVp9Decoder(fileManager)
        return try {
            val manifest = fileManager.decodeCachedWebmRgbaFrameSequenceJson(
                fileId = fileId,
                maxFrames = maxFrames,
                fallbackFrameIntervalMs = fallbackFrameIntervalMs,
            )
            checkCurrentLoad(generation)
            installFrameSequence(manifest, autoplay)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (t: Throwable) {
            checkCurrentLoad(generation)
            status("RGBA WebM frame sequence unavailable, falling back to PNG: ${t.message}")
            val manifest = fileManager.decodeCachedWebmFrameSequenceJson(
                fileId = fileId,
                maxFrames = maxFrames,
                fallbackFrameIntervalMs = fallbackFrameIntervalMs,
            )
            checkCurrentLoad(generation)
            installFrameSequence(manifest, autoplay)
        }
    }

    /** Prevents obsolete native results from replacing a newer frame sequence. */
    private suspend fun checkCurrentLoad(generation: Long) {
        currentCoroutineContext().ensureActive()
        if (generation != loadGeneration) throw CancellationException("WebM load was superseded")
    }

    fun requireWebmVp9Decoder(fileManager: FileManager): MpMediaEngineCapabilities {
        val capabilities = MpMediaEngineCapabilities.fromJson(fileManager.ffmpegProbeJson())
        require(capabilities.canDecodeWebmVp9) { capabilities.unavailableReason }
        return capabilities
    }

    fun play() {
        val activeSequence = sequence
        if (activeSequence == null || activeSequence.frameRecords.isEmpty()) {
            status("Load WebM frame sequence before play")
            return
        }
        playing = true
        if (visible) ensureFrameCallback()
        status("Playing WebM custom emoji")
    }

    fun pause() {
        playing = false
        stopFrameCallbackIfIdle()
        status("Paused WebM custom emoji")
    }

    fun stop() {
        playing = false
        currentFrameIndex = 0
        accumulatedMs = 0L
        lastFrameNanos = 0L
        stopFrameCallbackIfIdle()
        renderCurrentFrame()
        status("Stopped WebM custom emoji")
    }

    fun setVisible(visible: Boolean) {
        this.visible = visible
        if (visible && playing) {
            ensureFrameCallback()
        } else {
            stopFrameCallbackIfIdle()
        }
        status(if (visible) "Visible" else "Hidden")
    }

    override fun close() {
        loadGeneration += 1
        frameCallback?.let { Choreographer.getInstance().removeFrameCallback(it) }
        frameCallback = null
        sequence = null
        playing = false
        currentFrameIndex = 0
        accumulatedMs = 0L
        lastFrameNanos = 0L
    }

    private fun ensureFrameCallback() {
        if (frameCallback != null) return
        val choreographer = Choreographer.getInstance()
        val callback = object : Choreographer.FrameCallback {
            override fun doFrame(frameTimeNanos: Long) {
                val activeSequence = sequence
                if (!visible || !playing || activeSequence == null || activeSequence.frameRecords.isEmpty()) {
                    stopFrameCallbackIfIdle()
                    return
                }

                val deltaMs = if (lastFrameNanos == 0L) {
                    16L
                } else {
                    ((frameTimeNanos - lastFrameNanos).coerceAtLeast(1L) / 1_000_000L).coerceAtLeast(1L)
                }
                lastFrameNanos = frameTimeNanos
                accumulatedMs = accumulatedMs.saturatingAdd(deltaMs)

                val frameDuration = activeSequence.frameDurationMs.coerceAtLeast(1L)
                var advanced = false
                while (accumulatedMs >= frameDuration) {
                    accumulatedMs -= frameDuration
                    currentFrameIndex = (currentFrameIndex + 1) % activeSequence.frameRecords.size
                    advanced = true
                }
                if (advanced) renderCurrentFrame()
                choreographer.postFrameCallback(this)
            }
        }
        frameCallback = callback
        choreographer.postFrameCallback(callback)
    }

    private fun stopFrameCallbackIfIdle() {
        if (!visible || !playing) {
            frameCallback?.let { Choreographer.getInstance().removeFrameCallback(it) }
            frameCallback = null
            lastFrameNanos = 0L
        }
    }

    private fun renderCurrentFrame() {
        try {
            renderCurrentFrameOrThrow()
        } catch (t: Throwable) {
            status("Render WebM custom emoji frame failed: ${t.message}")
        }
    }

    private fun renderCurrentFrameOrThrow() {
        val activeSequence = sequence ?: return
        if (activeSequence.frameRecords.isEmpty()) return
        val index = currentFrameIndex.coerceIn(0, activeSequence.frameRecords.lastIndex)
        val frame = activeSequence.frameRecords[index]
        val bitmap = FrameBitmapCache.get(frame.cacheKey)
            ?: loadBitmap(frame, index).also { FrameBitmapCache.put(frame.cacheKey, it) }
        onFrame?.invoke(bitmap, index)
        frameListeners.forEach { listener ->
            listener(bitmap, index)
        }
    }

    private fun status(message: String) {
        onStatusChanged?.invoke(message)
    }

    private fun loadBitmap(frame: MpWebmEmojiFrameRecord, frameIndex: Int): Bitmap =
        when (frame.format) {
            MpWebmEmojiFrameFormat.PNG ->
                BitmapFactory.decodeFile(frame.path)
                    ?: throw IllegalArgumentException("Failed to decode WebM derived PNG frame $frameIndex: ${frame.path}")
            MpWebmEmojiFrameFormat.RGBA8_UNPREMULTIPLIED -> loadRgbaBitmap(frame, frameIndex)
        }

    private fun loadRgbaBitmap(frame: MpWebmEmojiFrameRecord, frameIndex: Int): Bitmap {
        val width = requireNotNull(frame.width) { "RGBA frame $frameIndex missing width" }
        val height = requireNotNull(frame.height) { "RGBA frame $frameIndex missing height" }
        val expectedByteCount = requireNotNull(frame.byteCount) { "RGBA frame $frameIndex missing byte_count" }
        val bytes = File(frame.path).readBytes()
        require(bytes.size == expectedByteCount && bytes.size == width * height * 4) {
            "Invalid RGBA frame bytes for frame $frameIndex: ${bytes.size}, expected ${width * height * 4}"
        }

        val pixels = IntArray(width * height)
        var byteIndex = 0
        for (pixelIndex in pixels.indices) {
            val r = bytes[byteIndex++].toInt() and 0xff
            val g = bytes[byteIndex++].toInt() and 0xff
            val b = bytes[byteIndex++].toInt() and 0xff
            val a = bytes[byteIndex++].toInt() and 0xff
            pixels[pixelIndex] = (a shl 24) or (r shl 16) or (g shl 8) or b
        }

        return Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888).also {
            it.setPixels(pixels, 0, width, 0, 0, width, height)
        }
    }

    companion object {
        fun clearSharedFrameCache() {
            FrameBitmapCache.clear()
        }
    }
}

private fun Long.saturatingAdd(rhs: Long): Long =
    if (Long.MAX_VALUE - this < rhs) Long.MAX_VALUE else this + rhs

private object FrameBitmapCache {
    private const val MAX_CACHE_BYTES = 48 * 1024 * 1024

    private val cache = object : LruCache<String, Bitmap>(MAX_CACHE_BYTES) {
        override fun sizeOf(key: String, value: Bitmap): Int = value.allocationByteCount
    }

    @Synchronized
    fun get(path: String): Bitmap? = cache.get(path)?.takeUnless { it.isRecycled }

    @Synchronized
    fun put(path: String, bitmap: Bitmap) {
        cache.put(path, bitmap)
    }

    @Synchronized
    fun clear() {
        cache.evictAll()
    }
}
