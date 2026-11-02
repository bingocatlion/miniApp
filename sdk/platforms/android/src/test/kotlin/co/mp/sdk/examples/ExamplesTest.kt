package co.mp.sdk.examples

import co.mp.sdk.ConnectionState
import co.mp.sdk.TestFixtures
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ExamplesTest {
    @Test
    fun `example config helper builds complete sdk config`() {
        val config = TestFixtures.sdkConfig("/tmp/example")

        assertEquals("https://api.example.com", config.apiEndpoint)
        assertEquals("/tmp/example", config.storagePath)
        assertEquals(1_000u, config.maxMessageHistorySize)
        assertTrue(config.enableNetworkCaching)
    }

    @Test
    fun `example tests use current message schema`() {
        val message = TestFixtures.message("example-msg")

        assertEquals("example-msg", message.id)
        assertEquals("alice", message.sender)
        assertEquals("bob", message.recipient)
        assertTrue(message.isEncrypted)
    }

    @Test
    fun `connection state enum reflects generated model`() {
        assertTrue(ConnectionState.values().contains(ConnectionState.DISCONNECTED))
        assertTrue(ConnectionState.values().contains(ConnectionState.CONNECTING))
        assertTrue(ConnectionState.values().contains(ConnectionState.CONNECTED))
        assertTrue(ConnectionState.values().contains(ConnectionState.RECONNECTING))
        assertTrue(ConnectionState.values().contains(ConnectionState.ERROR))
    }
}
