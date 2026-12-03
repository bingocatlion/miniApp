package co.mp.sdk

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class MpSdkUnitTest {
    @Test
    fun `platform configuration carries device identity`() {
        val config = TestFixtures.platformConfig()

        assertEquals("http://127.0.0.1:1", config.baseUrl)
        assertEquals("android-bindings-test", config.deviceId)
        assertEquals("android", config.platform)
        assertEquals(32, config.devicePublicKey.size)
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
