package co.mp.sdk.media.nativecompressor.light

import java.util.concurrent.atomic.AtomicBoolean

class NativeCompressionCancellationToken {
    private val cancelled = AtomicBoolean(false)

    fun cancel() {
        cancelled.set(true)
    }

    fun isCancelled(): Boolean = cancelled.get()
}
