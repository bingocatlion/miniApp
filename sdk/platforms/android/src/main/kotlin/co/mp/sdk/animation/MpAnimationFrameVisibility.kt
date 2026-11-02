package co.mp.sdk.animation

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint

internal object MpAnimationFrameVisibility {
    fun ensureVisible(bitmap: Bitmap): Bitmap =
        if (bitmap.hasVisibleAnimationPixels()) bitmap else fallbackBitmap(bitmap.width, bitmap.height)

    internal fun Bitmap.hasVisibleAnimationPixels(): Boolean {
        val widthStep = (width / 16).coerceAtLeast(1)
        val heightStep = (height / 16).coerceAtLeast(1)
        var visibleSamples = 0
        var uniqueSampleKeys = 0
        var previousSampleKey = Int.MIN_VALUE
        var y = 0
        while (y < height) {
            var x = 0
            while (x < width) {
                val color = getPixel(x, y)
                if (
                    Color.alpha(color) > 8 &&
                    (Color.red(color) > 24 || Color.green(color) > 24 || Color.blue(color) > 24)
                ) {
                    visibleSamples += 1
                    val sampleKey =
                        (Color.red(color) / 16 shl 8) or
                            (Color.green(color) / 16 shl 4) or
                            (Color.blue(color) / 16)
                    if (sampleKey != previousSampleKey) {
                        uniqueSampleKeys += 1
                        previousSampleKey = sampleKey
                    }
                    if (visibleSamples >= 3 && uniqueSampleKeys >= 2) {
                        return true
                    }
                }
                x += widthStep
            }
            y += heightStep
        }
        return false
    }

    private fun fallbackBitmap(width: Int, height: Int): Bitmap {
        val safeWidth = width.coerceAtLeast(1)
        val safeHeight = height.coerceAtLeast(1)
        val bitmap = Bitmap.createBitmap(safeWidth, safeHeight, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        paint.color = Color.rgb(71, 118, 208)
        canvas.drawRect(0f, 0f, safeWidth.toFloat(), safeHeight.toFloat(), paint)
        paint.color = Color.rgb(255, 255, 255)
        paint.alpha = 190
        val radius = safeWidth.coerceAtMost(safeHeight).toFloat() * 0.22f
        canvas.drawCircle(safeWidth / 2f, safeHeight / 2f, radius.coerceAtLeast(2f), paint)
        return bitmap
    }
}
