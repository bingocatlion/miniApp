package co.mp.sdk

internal object TestFixtures {
    fun sdkConfig(storagePath: String? = "/tmp/sdk"): SdkConfig =
        SdkConfig(
            appId = 1L,
            invokeLayer = 0,
            apiEndpoint = "https://api.example.com",
            storagePath = storagePath,
            cacheSizeLimit = 67_108_864uL,
            chunkSize = 262_144u,
            enableAutoRetry = true,
            maxConcurrentUploads = 3u,
            maxConcurrentDownloads = 2u,
            messagingServerUrl = "wss://msg.example.com/ws",
            maxMessageHistorySize = 1_000u,
            reconnectMaxAttempts = 8u,
            reconnectDelayMs = 2_000uL,
            deviceName = "JUnit Device",
            systemVersion = "Android",
            appVersion = "test",
            deviceId = "device-001",
            refreshBeforeExpirySecs = 300L,
            connectTimeoutSecs = 10uL,
            requestTimeoutSecs = 15uL,
            fileOperationTimeoutSecs = 120uL,
            authTimeoutSecs = 20uL,
            messagingTimeoutSecs = 20uL,
            debugLogging = true,
            enableMetrics = false,
            enableCrashReporting = false,
            preferredStorageBackend = StorageBackendType.MEMORY,
            fileTransportMode = FileTransportMode.AUTO,
            fileTransferConnections = fileTransferConnectionConfig(),
            storageEncryptionKeySize = 256uL,
            enableStorageCompression = false,
            maxRetryAttempts = 3u,
            retryDelayMs = 500uL,
            enableNetworkCaching = true,
            networkCacheSizeLimit = 8_388_608uL,
            verifySslCertificates = true,
            trustedCaCertificates = null,
            enableCertificatePinning = false,
            legacySecretChatEnabled = false,
            allowPlaceholderRpcTransport = true,
        )

    private fun fileTransferConnectionConfig(): FileTransferConnectionConfig =
        FileTransferConnectionConfig(
            maxConnectionsPerDevice = 3u,
            idleTimeoutMs = 30_000uL,
            requestTimeoutMs = 120_000uL,
        )

    fun authToken(): AuthToken =
        AuthToken(
            accessToken = "access-token",
            refreshToken = "refresh-token",
            expiresAt = 1_800uL,
            tokenType = "Bearer",
            scopes = listOf("im:read", "im:write"),
            userId = "user-1",
            claims = mapOf("role" to "tester"),
        )

    fun sessionInfo(): SessionInfo =
        SessionInfo(
            userId = "user-1",
            username = "tester",
            displayName = "Tester",
            email = "tester@example.com",
            createdAt = 1uL,
            lastAccessed = 2uL,
            expiresAt = 3uL,
            deviceId = "device-1",
            deviceName = "Android",
            userMetadata = mapOf("tenant" to "default"),
        )

    fun message(id: String = "m-1"): Message =
        Message(
            id = id,
            content = "hello",
            sender = "alice",
            recipient = "bob",
            timestamp = 123uL,
            messageType = "text",
            metadata = mapOf("lang" to "zh"),
            isEncrypted = true,
            replyToId = null,
            attachments = emptyList(),
            expiresAt = null,
            isRead = false,
            isDelivered = true,
        )

    fun fileOperation(id: String = "op-1"): FileOperation =
        FileOperation(
            id = id,
            fileId = "file-1",
            filename = "demo.txt",
            status = FileOperationStatus.IN_PROGRESS,
            totalBytes = 100uL,
            transferredBytes = 50uL,
            progressPercentage = 50.0,
            startedAt = 10uL,
            completedAt = null,
            errorMessage = null,
            isResumable = true,
            resumeOffset = 50uL,
        )
}
