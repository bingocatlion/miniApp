package co.mp.sdk

internal object TestFixtures {
    fun platformConfig(storageRoot: String = "/tmp/sdk"): MpConfig =
        MpConfig(
            hostKey = "hk_" + "A".repeat(24),
            hostSecret = "A".repeat(43),
            baseUrl = "http://127.0.0.1:1",
            authIssuer = null,
            storageRoot = storageRoot,
            deviceId = "android-bindings-test",
            platform = "android",
            devicePublicKey = ByteArray(32) { 2 },
            virtualFilePrefix = null,
            im = null,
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
