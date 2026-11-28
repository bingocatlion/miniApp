package co.mp.sdk.animation

import android.content.Context
import android.os.Looper
import android.util.AttributeSet
import android.view.View
import android.widget.ImageView
import co.mp.sdk.FileManager
import java.io.Closeable

class MpWebmEmojiPlayerView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
    defStyleAttr: Int = 0,
) : ImageView(context, attrs, defStyleAttr) {
    val playerController: MpWebmEmojiPlayerController = MpWebmEmojiPlayerController()
    private var frameSubscription: Closeable? = null

    init {
        scaleType = ScaleType.FIT_CENTER
        adjustViewBounds = false
        frameSubscription = playerController.addFrameListener { bitmap, _ ->
            val displayBitmap = MpAnimationFrameVisibility.ensureVisible(bitmap)
            if (Looper.myLooper() == Looper.getMainLooper()) {
                setImageBitmap(displayBitmap)
            } else {
                post {
                    setImageBitmap(displayBitmap)
                }
            }
        }
    }

    fun loadFrameSequence(manifestJson: String, autoplay: Boolean = false): MpWebmEmojiFrameSequence =
        playerController.loadFrameSequence(manifestJson, autoplay)

    suspend fun loadFromFileManager(
        fileManager: FileManager,
        fileId: String,
        maxFrames: UInt = 120u,
        fallbackFrameIntervalMs: UInt = 33u,
        autoplay: Boolean = false,
    ): MpWebmEmojiFrameSequence =
        playerController.loadFromFileManager(
            fileManager = fileManager,
            fileId = fileId,
            maxFrames = maxFrames,
            fallbackFrameIntervalMs = fallbackFrameIntervalMs,
            autoplay = autoplay,
        )

    fun play() = playerController.play()

    fun pause() = playerController.pause()

    fun stop() = playerController.stop()

    fun setPlayerVisible(visible: Boolean) = playerController.setVisible(visible)

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        playerController.setVisible(visibility == View.VISIBLE && alpha > 0f)
    }

    override fun onDetachedFromWindow() {
        playerController.setVisible(false)
        super.onDetachedFromWindow()
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        super.onMeasure(widthMeasureSpec, heightMeasureSpec)
        if (View.MeasureSpec.getMode(heightMeasureSpec) == View.MeasureSpec.UNSPECIFIED && measuredHeight == 0) {
            setMeasuredDimension(measuredWidth, minimumHeight)
        }
    }

    override fun onVisibilityChanged(changedView: View, visibility: Int) {
        super.onVisibilityChanged(changedView, visibility)
        playerController.setVisible(isAttachedToWindow && visibility == View.VISIBLE && alpha > 0f)
    }

    override fun setAlpha(alpha: Float) {
        super.setAlpha(alpha)
        playerController.setVisible(isAttachedToWindow && visibility == View.VISIBLE && alpha > 0f)
    }
}
