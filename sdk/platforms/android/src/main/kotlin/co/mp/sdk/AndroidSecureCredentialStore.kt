package co.mp.sdk

import android.content.Context
import android.os.Build
import androidx.annotation.RequiresApi

/** Keeps SDK refresh grants in Android Keystore-backed, app-private storage. */
@RequiresApi(Build.VERSION_CODES.M)
class AndroidSecureCredentialStore(context: Context) : PlatformSecureCredentialStore {
    private val storage = KeystoreSecureStorage(context)

    /** Loads the protected record on the SDK's blocking worker. */
    override fun readCredential(namespace: String): ByteArray? =
        protectedIo { storage.get(namespace, GRANTS_KEY) }

    /** Returns after the Keystore-backed replacement is committed. */
    override fun writeCredential(namespace: String, value: ByteArray) {
        try {
            protectedIo { storage.put(namespace, GRANTS_KEY, value) }
        } finally {
            value.fill(0)
        }
    }

    /** Deletes the protected record, accepting an absent entry. */
    override fun deleteCredential(namespace: String) =
        protectedIo { storage.delete(namespace, GRANTS_KEY) }

    /** Reports only the storage category through UniFFI. */
    private inline fun <T> protectedIo(operation: () -> T): T =
        try {
            operation()
        } catch (_: Exception) {
            throw SdkException.StorageException(
                PlatformRequestFailure(
                    code = 9020,
                    errorKey = "sdk.storage_error",
                    displayMessage = "Android secure credential storage failed",
                    requestId = null,
                    retryable = false,
                    detailsJson = null,
                    retryClass = "R0",
                ),
            )
        }

    private companion object {
        const val GRANTS_KEY = "grants"
    }
}
