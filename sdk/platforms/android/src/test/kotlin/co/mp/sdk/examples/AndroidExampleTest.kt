package co.mp.sdk.examples

import co.mp.sdk.ConnectionState
import co.mp.sdk.Message
import co.mp.sdk.MessageListener
import co.mp.sdk.TestFixtures
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class AndroidExampleTest {
    @Test
    fun `demo config uses unsigned timeout fields`() {
        val config = TestFixtures.sdkConfig("/tmp/android-example")

        assertEquals(10uL, config.connectTimeoutSecs)
        assertEquals(15uL, config.requestTimeoutSecs)
        assertEquals(20uL, config.authTimeoutSecs)
        assertEquals(20uL, config.messagingTimeoutSecs)
    }

    @Test
    fun `message listener contract is compatible with generated interface`() {
        var received: Message? = null
        var deletedId = ""

        val listener =
            object : MessageListener {
                override fun onMessage(message: Message) {
                    received = message
                }

                override fun onMessageDeleted(messageId: String) {
                    deletedId = messageId
                }

                override fun onMessageDeliveryReceipt(messageId: String, deliveredAt: ULong) = Unit

                override fun onMessageReadReceipt(messageId: String, userId: String, readAt: ULong) = Unit

                override fun onMessageUpdated(message: Message) {
                    received = message
                }

                override fun onTypingIndicator(userId: String, isTyping: Boolean) = Unit
            }

        listener.onMessage(TestFixtures.message("listener-msg"))
        listener.onMessageDeleted("listener-msg")

        assertEquals("listener-msg", received?.id)
        assertEquals("listener-msg", deletedId)
        assertTrue(ConnectionState.values().contains(ConnectionState.CONNECTED))
    }
}
