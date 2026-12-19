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
import java.util.concurrent.atomic.AtomicReference

@RunWith(AndroidJUnit4::class)
@SdkSuppress(minSdkVersion = 23)
class KeystoreSecureStorageTest {
    /** The native SDK switches between the two ports without changing the Keystore slot. */
    @Test
    fun keyedHostLogoutRemovesTheGrantsSlotAndPreservesSiblingRecords() = runBlocking {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val profile = "keyed-host-${UUID.randomUUID()}"
        val root = File(context.cacheDir, profile)
        val store = AndroidSecureCredentialStore(context)
        val removed = AtomicReference<Pair<String, String>>()
        val port = object : SecureStorage by store {
            /** Records the key only after the actual system-backed delete committed. */
            override fun delete(namespace: String, key: String) {
                store.delete(namespace, key)
                removed.set(namespace to key)
            }
        }
        val config = MpConfig(
            hostKey = "hk_${"A".repeat(24)}",
            hostSecret = "A".repeat(43),
            baseUrl = "http://127.0.0.1:1",
            authIssuer = null,
            storageRoot = root.absolutePath,
            deviceId = profile,
            platform = "android",
            devicePublicKey = ByteArray(32) { 2 },
            virtualFilePrefix = null,
            im = null,
        )
        val signer = object : PlatformDeviceSigner {
            /** Foundation creation and unbound logout do not sign requests. */
            override fun signDevice(input: ByteArray): ByteArray = error("unexpected device proof")
        }

        // Reopening the same profile must derive the same vault namespace.
        suspend fun openSdk(): MpSdk = MpSdkBuilder(config, signer).use { builder ->
            builder.setSecureStorage(port)
            builder.build()
        }

        var cleanupNamespace: String? = null
        try {
            openSdk().use { sdk ->
                sdk.onHostLogout()
                sdk.shutdown()
            }
            val (namespace, key) = checkNotNull(removed.getAndSet(null))
            cleanupNamespace = namespace
            assertEquals("grants", key)
            val original = byteArrayOf(0, -1, 42)
            store.writeCredential(namespace, original.copyOf())
            store.put(namespace, "host-state", original.copyOf())
            openSdk().use { it.shutdown() }
            assertNull(removed.get())
            assertArrayEquals(original, store.get(namespace, key))

            openSdk().use { sdk ->
                sdk.onHostLogout()
                sdk.shutdown()
            }
            assertEquals(namespace to key, removed.get())
            assertNull(store.readCredential(namespace))
            assertArrayEquals(original, store.get(namespace, "host-state"))
        } finally {
            cleanupNamespace?.let { namespace ->
                store.deleteCredential(namespace)
                store.delete(namespace, "host-state")
            }
            root.deleteRecursively()
        }
    }

    /** Both credential ports address the released grants slot in the system Keystore. */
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
            val reopened: SecureStorage = AndroidSecureCredentialStore(context)
            assertArrayEquals(secret, reopened.get(namespace, "grants"))
            assertNull(reopened.get(otherNamespace, "grants"))

            val keyedInput = replacement.copyOf()
            reopened.put(namespace, "grants", keyedInput)
            assertArrayEquals(ByteArray(replacement.size), keyedInput)
            reopened.put(namespace, "host-state", secret.copyOf())
            store.writeCredential(otherNamespace, secret.copyOf())
            assertArrayEquals(replacement, store.readCredential(namespace))
            reopened.delete(namespace, "grants")
            reopened.delete(namespace, "grants")
            assertNull(store.readCredential(namespace))
            assertArrayEquals(secret, reopened.get(namespace, "host-state"))
            assertArrayEquals(secret, store.readCredential(otherNamespace))
        } finally {
            store.deleteCredential(namespace)
            store.delete(namespace, "host-state")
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
