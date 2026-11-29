package co.mp.sdk

import android.content.Context
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.system.Os
import android.util.Base64
import android.util.Log
import androidx.annotation.RequiresApi
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.security.MessageDigest
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** Stores app-private credential bytes with an AndroidKeyStore key. Call from an I/O worker. */
@RequiresApi(Build.VERSION_CODES.M)
class KeystoreSecureStorage(context: Context) {
    init {
        require(Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            "KeystoreSecureStorage requires Android API 23"
        }
    }

    private val directory = File(context.applicationContext.noBackupFilesDir, STORAGE_DIRECTORY)

    /** Reads an entry, returning null when it is absent. Authentication and I/O errors propagate. */
    fun get(namespace: String, key: String): ByteArray? = withStorageLock {
        val slot = slotDigest(namespace, key)
        val file = entryFile(slot)
        if (!file.exists()) {
            Log.d(TAG, "Secure storage entry absent")
            return@withStorageLock null
        }
        val sealed = file.readBytes()
        if (sealed.size < NONCE_BYTES + TAG_BITS / Byte.SIZE_BITS) {
            throw IOException("Secure storage entry is truncated")
        }
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(
            Cipher.DECRYPT_MODE,
            encryptionKey(create = false),
            GCMParameterSpec(TAG_BITS, sealed, 0, NONCE_BYTES),
        )
        cipher.updateAAD(slot)
        cipher.doFinal(sealed, NONCE_BYTES, sealed.size - NONCE_BYTES).also {
            Log.d(TAG, "Secure storage entry read")
        }
    }

    /** Encrypts an entry and atomically replaces any previous value for its namespace and key. */
    fun put(namespace: String, key: String, value: ByteArray): Unit = withStorageLock {
        val slot = slotDigest(namespace, key)
        val file = entryFile(slot)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, encryptionKey(create = true))
        cipher.updateAAD(slot)
        val nonce = cipher.iv
        if (nonce.size != NONCE_BYTES) {
            throw GeneralSecurityException("AndroidKeyStore returned an unexpected GCM nonce length")
        }
        val sealed = cipher.doFinal(value)
        val pending = pendingFile(file)
        try {
            FileOutputStream(pending).use { output ->
                output.write(nonce)
                output.write(sealed)
                output.fd.sync()
            }
            Os.rename(pending.absolutePath, file.absolutePath)
        } catch (failure: Exception) {
            try {
                removeFile(pending)
            } catch (cleanup: IOException) {
                failure.addSuppressed(cleanup)
            }
            throw failure
        }
        Log.d(TAG, "Secure storage entry written")
    }

    /** Removes the entry and any interrupted write. Repeating the deletion succeeds. */
    fun delete(namespace: String, key: String): Unit = withStorageLock {
        val file = entryFile(slotDigest(namespace, key))
        removeFile(pendingFile(file))
        removeFile(file)
        Log.d(TAG, "Secure storage entry deleted")
    }

    /** Serializes key creation and file access across storage instances and app processes. */
    private fun <T> withStorageLock(action: () -> T): T = synchronized(processLock) {
        if (!directory.mkdirs() && !directory.isDirectory) {
            throw IOException("Cannot create Android secure storage directory")
        }
        RandomAccessFile(File(directory, "lock"), "rw").use { lockFile ->
            lockFile.channel.lock().use { action() }
        }
    }

    /** Loads the app's AES key, creating it only for a store without committed entries. */
    private fun encryptionKey(create: Boolean): SecretKey {
        val keyStore = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
        val existing = keyStore.getKey(KEY_ALIAS, null)
        if (existing != null) {
            return existing as? SecretKey ?: throw GeneralSecurityException("Invalid Android secure storage key")
        }
        val entries = directory.list() ?: throw IOException("Cannot list Android secure storage entries")
        if (!create || entries.any { it.endsWith(ENTRY_SUFFIX) }) {
            throw GeneralSecurityException("Android secure storage key is unavailable")
        }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE_PROVIDER)
        generator.init(
            KeyGenParameterSpec.Builder(KEY_ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setKeySize(256)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setRandomizedEncryptionRequired(true)
                .build(),
        )
        return generator.generateKey()
    }

    /** Frames the tuple so namespace and key boundaries are preserved in filenames and GCM AAD. */
    private fun slotDigest(namespace: String, key: String): ByteArray {
        val framed = ByteBuffer.allocate(Int.SIZE_BYTES + Char.SIZE_BYTES * (namespace.length + key.length))
        framed.putInt(namespace.length)
        namespace.forEach { framed.putChar(it) }
        key.forEach { framed.putChar(it) }
        return MessageDigest.getInstance("SHA-256").digest(framed.array())
    }

    /** Resolves a committed entry by its URL-safe digest. */
    private fun entryFile(slot: ByteArray): File {
        val encoded = Base64.encodeToString(slot, Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP)
        return File(directory, "$encoded$ENTRY_SUFFIX")
    }

    /** Keeps the staging file on the same filesystem so rename is atomic. */
    private fun pendingFile(entry: File): File = File(directory, "${entry.name}.pending")

    /** Removes a file and reports failures to delete existing data. */
    private fun removeFile(file: File) {
        if (!file.delete() && file.exists()) {
            throw IOException("Cannot delete Android secure storage entry")
        }
    }

    private companion object {
        const val TAG = "MpKeystoreStorage"
        const val KEYSTORE_PROVIDER = "AndroidKeyStore"
        const val KEY_ALIAS = "co.mp.sdk.secure-storage.v1"
        const val STORAGE_DIRECTORY = "mp-sdk-secure-storage-v1"
        const val ENTRY_SUFFIX = ".sealed"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val NONCE_BYTES = 12
        const val TAG_BITS = 128
        val processLock = Any()
    }
}
