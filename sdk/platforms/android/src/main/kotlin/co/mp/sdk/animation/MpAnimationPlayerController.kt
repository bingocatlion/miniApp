package co.mp.sdk.animation

import android.content.Context
import android.graphics.Bitmap
import android.view.Choreographer
import co.mp.sdk.AnimationManager
import org.json.JSONArray
import org.json.JSONObject
import java.io.Closeable
import java.util.concurrent.CopyOnWriteArrayList

class MpAnimationPlayerController(
    private val animationManager: AnimationManager = AnimationManager(),
) : Closeable {
    var onFrame: ((Bitmap, Int) -> Unit)? = null
    var onStatusChanged: ((String) -> Unit)? = null

    private val frameListeners = CopyOnWriteArrayList<(Bitmap, Int) -> Unit>()
    private var playerId: String? = null
    private var visible = false
    private var playing = false
    private var frameCallback: Choreographer.FrameCallback? = null
    private var lastFrameNanos: Long = 0L

    fun addFrameListener(listener: (Bitmap, Int) -> Unit): Closeable {
        frameListeners.add(listener)
        return Closeable { frameListeners.remove(listener) }
    }

    fun load(data: ByteArray, cacheKeyHint: String? = null): MpAnimationMetadata {
        releasePlayerOnly()

        val metadata = MpAnimationMetadata.fromJson(
            animationManager.loadAnimationJson(data, cacheKeyHint),
        )
        val options = JSONObject()
            .put("width", metadata.width)
            .put("height", metadata.height)
            .put("loop_enabled", true)
            .put("speed", 1.0)
            .put("initially_visible", visible)
            .put("autoplay", false)
            .toString()
        val player = JSONObject(animationManager.createPlayerJson(metadata.assetId, options))
        playerId = player.getString("player_id")
        onStatusChanged?.invoke("Loaded ${metadata.format}: ${metadata.frameCount} frames")
        renderCurrentFrame()
        return metadata
    }

    fun loadAsset(context: Context, assetPath: String): MpAnimationMetadata {
        val bytes = context.assets.open(assetPath).use { it.readBytes() }
        return load(bytes, assetPath)
    }

    fun play() {
        val id = playerId ?: return status("Load animation before play")
        try {
            animationManager.play(id)
            playing = true
            ensureFrameCallback()
            status("Playing")
        } catch (t: Throwable) {
            status("Play failed: ${t.message}")
        }
    }

    fun pause() {
        val id = playerId ?: return status("Load animation before pause")
        try {
            animationManager.pause(id)
            playing = false
            stopFrameCallbackIfIdle()
            status("Paused")
        } catch (t: Throwable) {
            status("Pause failed: ${t.message}")
        }
    }

    fun stop() {
        val id = playerId ?: return status("Load animation before stop")
        try {
            animationManager.stop(id)
            playing = false
            stopFrameCallbackIfIdle()
            renderCurrentFrame()
            status("Stopped")
        } catch (t: Throwable) {
            status("Stop failed: ${t.message}")
        }
    }

    fun seek(frameIndex: UInt) {
        val id = playerId ?: return status("Load animation before seek")
        try {
            animationManager.seek(id, frameIndex)
            renderCurrentFrame()
            status("Seek $frameIndex")
        } catch (t: Throwable) {
            status("Seek failed: ${t.message}")
        }
    }

    fun setVisible(visible: Boolean) {
        this.visible = visible
        try {
            playerId?.let { animationManager.setVisible(it, visible) }
            if (visible && playing) {
                ensureFrameCallback()
            } else {
                stopFrameCallbackIfIdle()
            }
            status(if (visible) "Visible" else "Hidden")
        } catch (t: Throwable) {
            status("Visibility failed: ${t.message}")
        }
    }

    fun cacheStatsJson(): String = animationManager.cacheStatsJson()

    fun runtimeInfoJson(): String = animationManager.runtimeInfoJson()

    fun clearFrameCache() {
        animationManager.clearFrameCache()
        status("Frame cache cleared")
    }

    override fun close() {
        frameCallback?.let { Choreographer.getInstance().removeFrameCallback(it) }
        frameCallback = null
        releasePlayerOnly()
        animationManager.destroy()
    }

    private fun releasePlayerOnly() {
        playerId?.let {
            try {
                animationManager.releasePlayer(it)
            } catch (_: Throwable) {
            }
        }
        playerId = null
        playing = false
        lastFrameNanos = 0L
    }

    private fun renderCurrentFrame() {
        val id = playerId ?: return
        try {
            renderFrame(JSONObject(animationManager.renderCurrentFrameJson(id)))
        } catch (t: Throwable) {
            status("Render failed: ${t.message}")
        }
    }

    private fun ensureFrameCallback() {
        if (frameCallback != null) return
        val choreographer = Choreographer.getInstance()
        val callback = object : Choreographer.FrameCallback {
            override fun doFrame(frameTimeNanos: Long) {
                if (!visible || !playing || playerId == null) {
                    stopFrameCallbackIfIdle()
                    return
                }

                val deltaMs = if (lastFrameNanos == 0L) {
                    16uL
                } else {
                    ((frameTimeNanos - lastFrameNanos).coerceAtLeast(1L) / 1_000_000L).toULong()
                }
                lastFrameNanos = frameTimeNanos

                try {
                    val frames = JSONArray(animationManager.tickVisiblePlayersJson(deltaMs))
                    if (frames.length() > 0) {
                        renderFrame(frames.getJSONObject(0))
                    }
                } catch (t: Throwable) {
                    status("Tick failed: ${t.message}")
                }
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

    private fun renderFrame(frame: JSONObject) {
        val width = frame.getInt("width")
        val height = frame.getInt("height")
        val frameIndex = frame.getInt("frame_index")
        val bytes = frame.getJSONArray("bytes")
        if (bytes.length() != width * height * 4) {
            throw IllegalArgumentException("Invalid RGBA frame byte count: ${bytes.length()}")
        }

        val pixels = IntArray(width * height)
        var byteIndex = 0
        for (pixelIndex in pixels.indices) {
            val r = bytes.getInt(byteIndex++).coerceIn(0, 255)
            val g = bytes.getInt(byteIndex++).coerceIn(0, 255)
            val b = bytes.getInt(byteIndex++).coerceIn(0, 255)
            val a = bytes.getInt(byteIndex++).coerceIn(0, 255)
            pixels[pixelIndex] = (a shl 24) or (r shl 16) or (g shl 8) or b
        }

        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        bitmap.setPixels(pixels, 0, width, 0, 0, width, height)
        onFrame?.invoke(bitmap, frameIndex)
        frameListeners.forEach { listener ->
            listener(bitmap, frameIndex)
        }
    }

    private fun status(message: String) {
        onStatusChanged?.invoke(message)
    }
}
