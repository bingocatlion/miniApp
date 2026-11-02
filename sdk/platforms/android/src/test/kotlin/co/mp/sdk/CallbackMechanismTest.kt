package co.mp.sdk

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class CallbackMechanismTest {
    @Test
    fun `progress listener receives expanded callbacks`() {
        var progressValue = 0uL
        var totalValue = 0uL
        var cancelled = false
        var completed = false
        var lastStage = ""

        val listener =
            object : ProgressListener {
                override fun onCancelled() {
                    cancelled = true
                }

                override fun onCompleted() {
                    completed = true
                }

                override fun onError(errorMessage: String) {
                    lastStage = errorMessage
                }

                override fun onProgress(current: ULong, total: ULong) {
                    progressValue = current
                    totalValue = total
                }

                override fun onProgressWithSpeed(current: ULong, total: ULong, speedBytesPerSec: Double) {
                    progressValue = current
                    totalValue = total
                }

                override fun onStageChanged(stageName: String, stageDescription: String) {
                    lastStage = "$stageName:$stageDescription"
                }
            }

        listener.onProgress(10uL, 100uL)
        listener.onProgressWithSpeed(20uL, 100uL, 5.5)
        listener.onStageChanged("upload", "chunk-1")
        listener.onCompleted()
        listener.onCancelled()

        assertEquals(20uL, progressValue)
        assertEquals(100uL, totalValue)
        assertEquals("upload:chunk-1", lastStage)
        assertTrue(completed)
        assertTrue(cancelled)
    }

    @Test
    fun `message and connection listeners use new signatures`() {
        var receivedMessageId = ""
        var deletedMessageId = ""
        var readBy = ""
        var lastState = ConnectionState.DISCONNECTED
        var reconnectAttempt = 0u

        val messageListener =
            object : MessageListener {
                override fun onMessage(message: Message) {
                    receivedMessageId = message.id
                }

                override fun onMessageDeleted(messageId: String) {
                    deletedMessageId = messageId
                }

                override fun onMessageDeliveryReceipt(messageId: String, deliveredAt: ULong) {
                    receivedMessageId = "$messageId@$deliveredAt"
                }

                override fun onMessageReadReceipt(messageId: String, userId: String, readAt: ULong) {
                    readBy = "$messageId:$userId:$readAt"
                }

                override fun onMessageUpdated(message: Message) {
                    receivedMessageId = message.id
                }

                override fun onTypingIndicator(userId: String, isTyping: Boolean) {
                    readBy = "$userId:$isTyping"
                }
            }

        val connectionListener =
            object : ConnectionStateListener {
                override fun onConnectionError(errorMessage: String) {
                    lastState = ConnectionState.ERROR
                }

                override fun onNetworkQualityChanged(qualityScore: Double) {
                    if (qualityScore > 0) lastState = ConnectionState.CONNECTING
                }

                override fun onReconnectAttempt(attemptNumber: UInt, maxAttempts: UInt) {
                    reconnectAttempt = attemptNumber
                }

                override fun onStateChange(state: ConnectionState) {
                    lastState = state
                }
            }

        messageListener.onMessage(TestFixtures.message("m-2"))
        messageListener.onMessageDeleted("m-2")
        messageListener.onMessageReadReceipt("m-2", "bob", 88uL)
        connectionListener.onReconnectAttempt(2u, 5u)
        connectionListener.onStateChange(ConnectionState.CONNECTED)

        assertEquals("m-2", receivedMessageId)
        assertEquals("m-2", deletedMessageId)
        assertEquals("m-2:bob:88", readBy)
        assertEquals(2u, reconnectAttempt)
        assertEquals(ConnectionState.CONNECTED, lastState)
    }
}
