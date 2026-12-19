package co.mp.sdk

internal open class TestProgressListener : ProgressListener {
    override fun onCancelled() = Unit

    override fun onCompleted() = Unit

    override fun onError(errorMessage: String) = Unit

    override fun onProgress(current: ULong, total: ULong) = Unit

    override fun onProgressWithSpeed(
        current: ULong,
        total: ULong,
        speedBytesPerSec: Double,
    ) = Unit

    override fun onStageChanged(
        stageName: String,
        stageDescription: String,
    ) = Unit
}

internal open class TestMessageListener : MessageListener {
    override fun onMessage(message: Message) = Unit

    override fun onMessageDeleted(messageId: String) = Unit

    override fun onMessageDeliveryReceipt(
        messageId: String,
        deliveredAt: ULong,
    ) = Unit

    override fun onMessageReadReceipt(
        messageId: String,
        userId: String,
        readAt: ULong,
    ) = Unit

    override fun onMessageUpdated(message: Message) = Unit

    override fun onTypingIndicator(
        userId: String,
        isTyping: Boolean,
    ) = Unit
}

internal open class TestConnectionStateListener : ConnectionStateListener {
    override fun onConnectionError(errorMessage: String) = Unit

    override fun onNetworkQualityChanged(qualityScore: Double) = Unit

    override fun onReconnectAttempt(
        attemptNumber: UInt,
        maxAttempts: UInt,
    ) = Unit

    override fun onStateChange(state: ConnectionState) = Unit
}

internal fun testMessage(
    id: Any,
    sender: Any,
    recipient: Any = "recipient",
    content: String,
    timestamp: ULong = System.currentTimeMillis().toULong(),
    messageType: String? = "text",
    isRead: Boolean = false,
    isDelivered: Boolean = false,
): Message =
    Message(
        id = id.toString(),
        content = content,
        sender = sender.toString(),
        recipient = recipient.toString(),
        timestamp = timestamp,
        messageType = messageType,
        metadata = null,
        isEncrypted = false,
        replyToId = null,
        attachments = null,
        expiresAt = null,
        isRead = isRead,
        isDelivered = isDelivered,
    )
