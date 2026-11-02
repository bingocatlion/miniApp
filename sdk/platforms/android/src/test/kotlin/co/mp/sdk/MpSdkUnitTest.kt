package co.mp.sdk

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class MpSdkUnitTest {
    @Test
    fun `sdk config fields are mapped with unsigned types`() {
        val config = TestFixtures.sdkConfig()

        assertEquals("https://api.example.com", config.apiEndpoint)
        assertEquals(67_108_864uL, config.cacheSizeLimit)
        assertEquals(262_144u, config.chunkSize)
        assertEquals(3u, config.maxConcurrentUploads)
        assertEquals(300L, config.refreshBeforeExpirySecs)
        assertEquals(StorageBackendType.MEMORY, config.preferredStorageBackend)
        assertTrue(config.enableAutoRetry)
    }

    @Test
    fun `auth token follows new expiresAt schema`() {
        val token = TestFixtures.authToken()

        assertEquals("access-token", token.accessToken)
        assertEquals(1_800uL, token.expiresAt)
        assertEquals("Bearer", token.tokenType)
        assertEquals("user-1", token.userId)
    }

    @Test
    fun `message model uses sender recipient and flags`() {
        val message = TestFixtures.message()

        assertEquals("alice", message.sender)
        assertEquals("bob", message.recipient)
        assertTrue(message.isEncrypted)
        assertFalse(message.isRead)
        assertTrue(message.isDelivered)
    }
}
