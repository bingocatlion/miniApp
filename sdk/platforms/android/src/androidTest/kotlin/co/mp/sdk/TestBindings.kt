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

internal fun testSdkConfig(
    apiEndpoint: String = "https://api.example.com",
    storagePath: String? = null,
    cacheSizeLimit: ULong = 50UL * 1024UL * 1024UL,
    chunkSize: UInt = 1024U * 1024U,
    enableAutoRetry: Boolean = true,
    maxConcurrentUploads: UInt = 2U,
    maxConcurrentDownloads: UInt = 2U,
    messagingServerUrl: String? = "wss://messaging.example.com/ws",
    debugLogging: Boolean = false,
    deviceName: String = "Android Instrumentation Test",
    refreshBeforeExpirySecs: Long = 300L,
): SdkConfig =
    SdkConfig(
        appId = 1L,
        invokeLayer = 158,
        apiEndpoint = apiEndpoint,
        storagePath = storagePath,
        cacheSizeLimit = cacheSizeLimit,
        chunkSize = chunkSize,
        enableAutoRetry = enableAutoRetry,
        maxConcurrentUploads = maxConcurrentUploads,
        maxConcurrentDownloads = maxConcurrentDownloads,
        messagingServerUrl = messagingServerUrl,
        maxMessageHistorySize = 1_000U,
        reconnectMaxAttempts = 3U,
        reconnectDelayMs = 1_000UL,
        deviceName = deviceName,
        systemVersion = "android-test",
        appVersion = "1.0.0-test",
        deviceId = null,
        refreshBeforeExpirySecs = refreshBeforeExpirySecs,
        connectTimeoutSecs = 30UL,
        requestTimeoutSecs = 30UL,
        fileOperationTimeoutSecs = 120UL,
        authTimeoutSecs = 30UL,
        messagingTimeoutSecs = 30UL,
        debugLogging = debugLogging,
        enableMetrics = false,
        enableCrashReporting = false,
        preferredStorageBackend = StorageBackendType.MEMORY,
        fileTransportMode = FileTransportMode.HTTP,
        fileTransferConnections = FileTransferConnectionConfig(
            maxConnectionsPerDevice = 2U,
            idleTimeoutMs = 30_000UL,
            requestTimeoutMs = 120_000UL,
        ),
        storageEncryptionKeySize = 32UL,
        enableStorageCompression = false,
        maxRetryAttempts = 3U,
        retryDelayMs = 1_000UL,
        enableNetworkCaching = false,
        networkCacheSizeLimit = 10UL * 1024UL * 1024UL,
        verifySslCertificates = true,
        trustedCaCertificates = null,
        enableCertificatePinning = false,
        legacySecretChatEnabled = false,
        allowPlaceholderRpcTransport = true,
    )
