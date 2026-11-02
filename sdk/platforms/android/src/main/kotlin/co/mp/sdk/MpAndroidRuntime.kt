package co.mp.sdk

import android.content.Context
import android.util.Log
import java.util.concurrent.atomic.AtomicBoolean

data class MpAndroidRuntimeStatus(
    val initialized: Boolean,
    val alreadyInitialized: Boolean,
    val error: String?,
)

object MpAndroidRuntime {
    private const val TAG = "MpAndroidRuntime"
    private val initialized = AtomicBoolean(false)

    @JvmStatic
    fun initialize(context: Context): MpAndroidRuntimeStatus {
        val appContext = context.applicationContext ?: context
        if (initialized.get()) {
            return MpAndroidRuntimeStatus(
                initialized = true,
                alreadyInitialized = true,
                error = null,
            )
        }

        return try {
            System.loadLibrary("mp_sdk_ffi")
            val result = initializeNative(appContext)
            if (result == 0) {
                val alreadyInitialized = !initialized.compareAndSet(false, true)
                Log.i(TAG, if (alreadyInitialized) "runtime=already_initialized" else "runtime=initialized")
                MpAndroidRuntimeStatus(
                    initialized = true,
                    alreadyInitialized = alreadyInitialized,
                    error = null,
                )
            } else {
                val message = "native initialization failed with code $result"
                Log.e(TAG, message)
                MpAndroidRuntimeStatus(
                    initialized = false,
                    alreadyInitialized = false,
                    error = message,
                )
            }
        } catch (t: Throwable) {
            val message = t.message ?: t.javaClass.simpleName
            Log.e(TAG, "runtime=failed: $message", t)
            MpAndroidRuntimeStatus(
                initialized = false,
                alreadyInitialized = false,
                error = message,
            )
        }
    }

    @JvmStatic
    fun statusForTest(
        initialized: Boolean,
        alreadyInitialized: Boolean,
        error: String?,
    ): MpAndroidRuntimeStatus =
        MpAndroidRuntimeStatus(
            initialized = initialized,
            alreadyInitialized = alreadyInitialized,
            error = error,
        )

    @JvmStatic
    private external fun initializeNative(context: Context): Int
}
