package co.mp.sdk

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.filters.SdkSuppress
import androidx.test.platform.app.InstrumentationRegistry
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.util.UUID

@RunWith(AndroidJUnit4::class)
@SdkSuppress(minSdkVersion = 23)
class KeystoreSecureStorageTest {
    /** Exercises the UniFFI host adapter through the system Keystore. */
    @Test
    fun hostCredentialRecordReopensAndIsDeletedByNamespace() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val namespace = "credential-test-${UUID.randomUUID()}"
        val otherNamespace = "$namespace-other"
        val secret = byteArrayOf(0, -1, 4)
        val replacement = byteArrayOf(42)
        val store = AndroidSecureCredentialStore(context)
        try {
            val input = secret.copyOf()
            store.writeCredential(namespace, input)
            assertArrayEquals(ByteArray(secret.size), input)
            val reopened = AndroidSecureCredentialStore(context)
            assertArrayEquals(secret, reopened.readCredential(namespace))
            assertNull(reopened.readCredential(otherNamespace))

            reopened.writeCredential(namespace, replacement.copyOf())
            store.writeCredential(otherNamespace, secret.copyOf())
            assertArrayEquals(replacement, store.readCredential(namespace))
            reopened.deleteCredential(namespace)
            reopened.deleteCredential(namespace)
            assertNull(store.readCredential(namespace))
            assertArrayEquals(secret, store.readCredential(otherNamespace))
        } finally {
            store.deleteCredential(namespace)
            store.deleteCredential(otherNamespace)
        }
    }

    @Test
    fun binaryEntriesSurviveReopeningAndStayIsolatedByNamespace() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val namespace = "keystore-test-${UUID.randomUUID()}"
        val otherNamespace = "$namespace-other"
        val store = KeystoreSecureStorage(context)
        val secret = byteArrayOf(0, -1, 12, -128)
        val replacement = byteArrayOf(42)

        try {
            assertNull(store.get(namespace, "token"))
            store.put(namespace, "token", secret)
            store.put(otherNamespace, "token", replacement)
            val reopened = KeystoreSecureStorage(context)
            assertArrayEquals(secret, reopened.get(namespace, "token"))
            assertArrayEquals(replacement, reopened.get(otherNamespace, "token"))
            assertNull(reopened.get(namespace, "other-key"))

            reopened.put(namespace, "token", byteArrayOf())
            assertArrayEquals(byteArrayOf(), store.get(namespace, "token"))
            reopened.delete(namespace, "token")
            reopened.delete(namespace, "token")
            assertNull(store.get(namespace, "token"))
            assertArrayEquals(replacement, store.get(otherNamespace, "token"))
        } finally {
            store.delete(namespace, "token")
            store.delete(otherNamespace, "token")
        }
    }

    @Test
    fun ciphertextAuthenticatesItsSlotAndUsesAnOpaqueAndroidKey() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val namespace = "keystore-test-${UUID.randomUUID()}"
        val otherNamespace = "$namespace-other"
        val store = KeystoreSecureStorage(context)
        val directory = File(context.noBackupFilesDir, "mp-sdk-secure-storage-v1")
        val existing = sealedEntries(directory)
        val secret = ByteArray(32) { it.toByte() }

        try {
            store.put(namespace, "token", secret)
            val first = (sealedEntries(directory) - existing).single()
            val initialCiphertext = first.readBytes()
            store.put(namespace, "token", secret)
            assertFalse(initialCiphertext.contentEquals(first.readBytes()))
            assertFalse(secret.contentEquals(first.readBytes()))

            val keyStore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
            assertNull(checkNotNull(keyStore.getKey("co.mp.sdk.secure-storage.v1", null)).encoded)

            store.put(otherNamespace, "token", byteArrayOf(88))
            val second = (sealedEntries(directory) - existing - first).single()
            first.copyTo(second, overwrite = true)
            assertThrows(GeneralSecurityException::class.java) {
                store.get(otherNamespace, "token")
            }
            assertArrayEquals(secret, store.get(namespace, "token"))
        } finally {
            store.delete(namespace, "token")
            store.delete(otherNamespace, "token")
        }
    }

    @Test
    fun anInterruptedWriteLeavesTheCommittedValueReadable() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val namespace = "keystore-test-${UUID.randomUUID()}"
        val store = KeystoreSecureStorage(context)
        val directory = File(context.noBackupFilesDir, "mp-sdk-secure-storage-v1")
        val existing = sealedEntries(directory)
        val secret = byteArrayOf(9, 8, 7)

        try {
            store.put(namespace, "token", secret)
            val committed = (sealedEntries(directory) - existing).single()
            val pending = File(directory, "${committed.name}.pending")
            pending.writeBytes(byteArrayOf(1, 2))

            val reopened = KeystoreSecureStorage(context)
            assertArrayEquals(secret, reopened.get(namespace, "token"))
            reopened.delete(namespace, "token")
            assertFalse(pending.exists())
            assertFalse(committed.exists())
        } finally {
            store.delete(namespace, "token")
        }
    }

    @Test
    fun platformHostStartsWithTheStoredWire2Key() = runBlocking {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val namespace = "keystore-test-${UUID.randomUUID()}"
        val store = KeystoreSecureStorage(context)
        val storageRoot = File(context.cacheDir, namespace)

        try {
            store.put(namespace, "wire2-noise-key", ByteArray(32) { 9 })
            val reopened = KeystoreSecureStorage(context)
            val noise = checkNotNull(reopened.get(namespace, "wire2-noise-key"))
            val config = MpConfig(
                hostKey = "hk_${"A".repeat(24)}",
                hostSecret = "A".repeat(43),
                baseUrl = "http://127.0.0.1:1",
                authIssuer = null,
                storageRoot = storageRoot.absolutePath,
                deviceId = "android-keystore-test",
                platform = "android",
                devicePublicKey = ByteArray(32) { 2 },
                virtualFilePrefix = null,
                im = MpWire2Config("android-keystore-test", noise),
            )
            val signer = object : PlatformDeviceSigner {
                override fun signDevice(input: ByteArray): ByteArray =
                    error("Foundation initialization must not sign network requests")
            }
            try {
                MpSdkBuilder(config, signer).use { builder ->
                    builder.build().use { sdk ->
                        try {
                            assertEquals("ready", JSONObject(sdk.readinessJson()).getString("foundation"))
                        } finally {
                            sdk.shutdown()
                        }
                        assertEquals("stopped", JSONObject(sdk.readinessJson()).getString("foundation"))
                    }
                }
            } finally {
                noise.fill(0)
            }
        } finally {
            store.delete(namespace, "wire2-noise-key")
            storageRoot.deleteRecursively()
        }
    }

    /** Lists committed entries so the test modifies only the records it created. */
    private fun sealedEntries(directory: File): Set<File> =
        directory.listFiles()?.filter { it.extension == "sealed" }?.toSet().orEmpty()
}
