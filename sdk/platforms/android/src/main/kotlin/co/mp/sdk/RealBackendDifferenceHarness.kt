package co.mp.sdk

import kotlinx.coroutines.delay

data class RealBackendDifferenceHarnessConfig(
    val apiEndpoint: String,
    val appId: Long,
    val receiverUserId: Long,
    val senderUserId: Long,
    val receiverAuthJson: String,
    /** SDK storage directory, not a database file; updates live in `<storageDir>/updates_storage.db`. */
    val storageDir: String,
    val expectedText: String,
    val tooLongPtsTotalLimit: Int = 1,
    val e2eeChatId: Long = 7006L,
    val requireE2eeQtsFailureMetrics: Boolean = false,
    val requireModeration501: Boolean = false,
    val requireAuthorizationTtl: Boolean = false,
    val requireInitConnectionForbidden: Boolean = false,
    val preferredStorageBackend: StorageBackendType = StorageBackendType.SQLITE,
    val requireTooLongListener: Boolean = false,
)

data class RealBackendDifferenceHarnessResult(
    val peerId: Long,
    val messageId: String?,
    val backendName: String,
    val holeOpenTotal: ULong,
    val holeHitTotal: ULong,
    val holeCloseTotal: ULong,
    val historyFetchTotal: ULong,
    val text: String,
    val recoveryEvents: List<String> = emptyList(),
    val e2eeMetricsBefore: E2eeMetricsSnapshot? = null,
    val e2eeMetricsAfter: E2eeMetricsSnapshot? = null,
    val syncReturnedError: Boolean = false,
    val moderation501Verified: Boolean = false,
    val authorizationTtlVerified: Boolean = false,
    val initConnectionForbiddenVerified: Boolean = false,
)

object RealBackendDifferenceHarness {
    /** Runs the configured operation after awaiting native client initialization. */
    suspend fun run(config: RealBackendDifferenceHarnessConfig): RealBackendDifferenceHarnessResult {
        if (config.requireE2eeQtsFailureMetrics) {
            return runE2eeQtsFailureMetrics(config)
        }
        if (config.requireModeration501) {
            return runModeration501(config)
        }
        if (config.requireAuthorizationTtl) {
            return runAuthorizationTtl(config)
        }
        if (config.requireInitConnectionForbidden) {
            return runInitConnectionForbidden(config)
        }

        val authManager = AuthManager(config.apiEndpoint)
        val messagingClient =
            MessagingClient.newWithStorageConfig(
                config.apiEndpoint,
                authManager,
                config.preferredStorageBackend,
                config.storageDir,
            )
        try {
            val listener = RecordingSdkUpdateListener()
            if (config.requireTooLongListener) {
                messagingClient.setUpdateListener(listener)
            }

            messagingClient.configureProtocolRuntimeWithStorageAndAppId(
                config.receiverUserId.toString(),
                accessToken(config),
                config.apiEndpoint,
                config.preferredStorageBackend,
                config.storageDir,
                config.appId,
            )

            val backendName = messagingClient.getUpdatesStorageBackendName()
            check(backendName == "rusqlite") {
                "expected rusqlite updates storage, got $backendName"
            }

            val before = messagingClient.getHoleMetricsSnapshot()
            val messages =
                messagingClient.getMessageHistoryWithCursor(
                    20u,
                    null,
                    config.senderUserId.toString(),
                )
            val after = messagingClient.getHoleMetricsSnapshot()

            check(after.holeOpenTotal > before.holeOpenTotal) {
                "holeOpenTotal did not increase: " +
                    "before=${before.holeOpenTotal} after=${after.holeOpenTotal}"
            }
            check(after.historyFetchTotal == before.historyFetchTotal) {
                "Android App-facing difference recovery should not call messages.getHistory: " +
                    "before=${before.historyFetchTotal} after=${after.historyFetchTotal}"
            }

            if (config.requireTooLongListener) {
                check(after.holeCloseTotal >= before.holeCloseTotal) {
                    "holeCloseTotal regressed during differenceTooLong rebuild: " +
                        "before=${before.holeCloseTotal} after=${after.holeCloseTotal}"
                }
                val recoveryEvents = waitForTooLongRecoveryEvents(listener)
                return RealBackendDifferenceHarnessResult(
                    peerId = config.senderUserId,
                    messageId = null,
                    backendName = backendName,
                    holeOpenTotal = after.holeOpenTotal,
                    holeHitTotal = after.holeHitTotal,
                    holeCloseTotal = after.holeCloseTotal,
                    historyFetchTotal = after.historyFetchTotal,
                    text = config.expectedText,
                    recoveryEvents = recoveryEvents,
                )
            }

            check(after.holeCloseTotal > before.holeCloseTotal) {
                "holeCloseTotal did not increase after difference recovery: " +
                    "before=${before.holeCloseTotal} after=${after.holeCloseTotal}"
            }

            val recovered = messages.firstOrNull { it.content == config.expectedText }
                ?: error(
                    "Android App-facing history did not contain expected text: " +
                        "${config.expectedText}; returned=${messages.map { it.content }}",
                )

            return RealBackendDifferenceHarnessResult(
                peerId = config.senderUserId,
                messageId = recovered.id,
                backendName = backendName,
                holeOpenTotal = after.holeOpenTotal,
                holeHitTotal = after.holeHitTotal,
                holeCloseTotal = after.holeCloseTotal,
                historyFetchTotal = after.historyFetchTotal,
                text = config.expectedText,
            )
        } finally {
            messagingClient.close()
            authManager.close()
        }
    }

    private suspend fun waitForTooLongRecoveryEvents(listener: RecordingSdkUpdateListener): List<String> {
        repeat(50) {
            val events = listener.snapshot()
            val hasHistoryInvalidated =
                events.any {
                    it.kind == "history_invalidated" &&
                        it.payloadJson.contains("\"reason\":\"updates_too_long_rebuild\"")
                }
            val hasDatabaseRebuilt = events.any { it.kind == "database_rebuilt" }
            val hasSyncCompleted = events.any { it.kind == "sync_completed" }
            if (hasHistoryInvalidated && hasDatabaseRebuilt && hasSyncCompleted) {
                return events
                    .filter {
                        it.kind == "history_invalidated" ||
                            it.kind == "database_rebuilt" ||
                            it.kind == "sync_completed"
                    }
                    .map { it.kind }
            }
            delay(100)
        }
        error(
            "missing Android tooLong recovery events: " +
            listener.snapshot().map { "${it.kind}:${it.payloadJson}" },
        )
    }

    private fun accessToken(config: RealBackendDifferenceHarnessConfig): String =
        if (config.requireTooLongListener) {
            "AUTH_JSON_PTS_TOTAL_LIMIT:${config.tooLongPtsTotalLimit.coerceAtLeast(1)}:${config.receiverAuthJson}"
        } else {
            "AUTH_JSON:${config.receiverAuthJson}"
        }

    private suspend fun runE2eeQtsFailureMetrics(
        config: RealBackendDifferenceHarnessConfig,
    ): RealBackendDifferenceHarnessResult {
        val authManager = AuthManager(config.apiEndpoint)
        val client =
            MessagingClient.newWithStorageConfig(
                config.apiEndpoint,
                authManager,
                StorageBackendType.SQLITE,
                config.storageDir,
            )
        try {
            client.configureProtocolRuntimeWithStorageAndAppId(
                config.receiverUserId.toString(),
                "AUTH_JSON:${config.receiverAuthJson}",
                config.apiEndpoint,
                StorageBackendType.SQLITE,
                config.storageDir,
                config.appId,
            )
            client.e2eeInitPrivateRuntime(
                config.receiverUserId,
                "android-service-smoke-receiver-device",
                E2eePrivateStoreBackendType.MEMORY,
                null,
                null,
            )
            client.e2eeAttachPrivateRuntimeToUpdates()
            client.e2eeSetChatPeerMapping(config.e2eeChatId, config.senderUserId)

            val before = client.getE2eeMetricsSnapshot()
            var after = before
            var syncReturnedError = false
            for (attempt in 0 until 5) {
                try {
                    client.triggerUpdatesSyncOnce()
                } catch (_: SdkException) {
                    syncReturnedError = true
                }
                after = client.getE2eeMetricsSnapshot()
                if (after.e2eeSyncRollbackTotal > before.e2eeSyncRollbackTotal &&
                    after.decryptFailureTotal > before.decryptFailureTotal
                ) {
                    break
                }
            }

            check(after.e2eeSyncBatchTotal == before.e2eeSyncBatchTotal) {
                "Android App-facing e2eeSyncBatchTotal changed on failed batch: " +
                    "before=${before.e2eeSyncBatchTotal} after=${after.e2eeSyncBatchTotal}"
            }
            check(after.e2eeSyncRollbackTotal > before.e2eeSyncRollbackTotal) {
                "Android App-facing e2eeSyncRollbackTotal did not advance: " +
                    "before=${before.e2eeSyncRollbackTotal} after=${after.e2eeSyncRollbackTotal}"
            }
            check(after.decryptFailureTotal > before.decryptFailureTotal) {
                "Android App-facing decryptFailureTotal did not advance: " +
                    "before=${before.decryptFailureTotal} after=${after.decryptFailureTotal}"
            }

            return RealBackendDifferenceHarnessResult(
                peerId = config.senderUserId,
                messageId = null,
                backendName = "sdk-client",
                holeOpenTotal = 0UL,
                holeHitTotal = 0UL,
                holeCloseTotal = 0UL,
                historyFetchTotal = 0UL,
                text = config.expectedText,
                e2eeMetricsBefore = before,
                e2eeMetricsAfter = after,
                syncReturnedError = syncReturnedError,
            )
        } finally {
            client.close()
            authManager.close()
        }
    }

    private suspend fun runModeration501(
        config: RealBackendDifferenceHarnessConfig,
    ): RealBackendDifferenceHarnessResult {
        val authManager = AuthManager(config.apiEndpoint)
        val client = MessagingClient.newWithStorageConfig(
            config.apiEndpoint,
            authManager,
            config.preferredStorageBackend,
            config.storageDir,
        )
        try {
            client.configureProtocolRuntimeWithStorageAndAppId(
                config.receiverUserId.toString(),
                "AUTH_JSON:${config.receiverAuthJson}",
                config.apiEndpoint,
                config.preferredStorageBackend,
                config.storageDir,
                config.appId,
            )
            val peer = PeerId(PeerType.CHANNEL, 7001L, 1L)
            requireApi501("channels.reportSpam") {
                client.reportChannelSpam(peer, config.senderUserId, listOf(1L))
            }
            requireApi501("channels.reportAntiSpamFalsePositive") {
                client.reportChannelAntispamFalsePositive(peer, 1L)
            }
            return RealBackendDifferenceHarnessResult(
                peerId = config.senderUserId,
                messageId = null,
                backendName = "sdk-client",
                holeOpenTotal = 0UL,
                holeHitTotal = 0UL,
                holeCloseTotal = 0UL,
                historyFetchTotal = 0UL,
                text = config.expectedText,
                moderation501Verified = true,
            )
        } finally {
            client.close()
            authManager.close()
        }
    }

    private suspend fun runAuthorizationTtl(
        config: RealBackendDifferenceHarnessConfig,
    ): RealBackendDifferenceHarnessResult {
        val authManager = AuthManager(config.apiEndpoint)
        val client = MessagingClient.newWithStorageConfig(
            config.apiEndpoint,
            authManager,
            config.preferredStorageBackend,
            config.storageDir,
        )
        try {
            client.configureProtocolRuntimeWithStorageAndAppId(
                config.receiverUserId.toString(),
                "AUTH_JSON:${config.receiverAuthJson}",
                config.apiEndpoint,
                config.preferredStorageBackend,
                config.storageDir,
                config.appId,
            )
            val authorizationTtlResponse = client.accountSetAuthorizationTtlRaw(listOf(0x08u, 30u))
            check(
                authorizationTtlResponse == listOf(
                    0x08u.toUByte(),
                    0x01u.toUByte(),
                ),
            ) {
                "account.setAuthorizationTTL did not return protobuf Bool=true: " +
                    "response=$authorizationTtlResponse"
            }
            var rejectedLocally = false
            try {
                client.accountSetAuthorizationTtlRaw(listOf(0x08u, 0u))
            } catch (_: SdkException) {
                rejectedLocally = true
            }
            check(rejectedLocally) { "zero authorization TTL was not rejected locally" }
            return RealBackendDifferenceHarnessResult(
                peerId = config.senderUserId,
                messageId = null,
                backendName = "sdk-client",
                holeOpenTotal = 0UL,
                holeHitTotal = 0UL,
                holeCloseTotal = 0UL,
                historyFetchTotal = 0UL,
                text = config.expectedText,
                authorizationTtlVerified = true,
            )
        } finally {
            client.close()
            authManager.close()
        }
    }

    private suspend fun runInitConnectionForbidden(
        config: RealBackendDifferenceHarnessConfig,
    ): RealBackendDifferenceHarnessResult {
        val authManager = AuthManager(config.apiEndpoint)
        val client = MessagingClient.newWithStorageConfig(
            config.apiEndpoint,
            authManager,
            config.preferredStorageBackend,
            config.storageDir,
        )
        try {
            client.configureProtocolRuntimeWithStorageAndAppId(
                config.receiverUserId.toString(),
                "AUTH_JSON:${config.receiverAuthJson}",
                config.apiEndpoint,
                config.preferredStorageBackend,
                config.storageDir,
                config.appId,
            )
            val request = listOf(
                0x08u, 0xa9u, 0x46u, 0x12u, 0x09u, 0x73u, 0x64u, 0x6bu,
                0x2du, 0x73u, 0x6du, 0x6fu, 0x6bu, 0x65u, 0x52u, 0x1du,
                0x08u, 0x01u, 0x12u, 0x0eu, 0x68u, 0x65u, 0x6cu, 0x70u,
                0x2eu, 0x67u, 0x65u, 0x74u, 0x43u, 0x6fu, 0x6eu, 0x66u,
                0x69u, 0x67u, 0x18u, 0xebu, 0xb0u, 0xe4u, 0xa7u, 0xfcu,
                0xffu, 0xffu, 0xffu, 0xffu, 0x01u,
            ).map { it.toUByte() }
            try {
                client.initConnectionRaw(request)
                error("initConnection unexpectedly succeeded; expected API 403")
            // Non-501 protocol failures are intentionally represented by the
            // generated generic API exception; the smoke runner verifies 403
            // against the authenticated Backend log.
            } catch (_: SdkException.ApiException) {
            }
            return RealBackendDifferenceHarnessResult(
                peerId = config.senderUserId,
                messageId = null,
                backendName = "sdk-client",
                holeOpenTotal = 0UL,
                holeHitTotal = 0UL,
                holeCloseTotal = 0UL,
                historyFetchTotal = 0UL,
                text = config.expectedText,
                initConnectionForbiddenVerified = true,
            )
        } finally {
            client.close()
            authManager.close()
        }
    }

    private suspend fun requireApi501(operation: String, call: suspend () -> Unit) {
        try {
            call()
        } catch (error: SdkException.ApiError501) {
            check(error.message?.contains("501") == true) {
                "$operation returned malformed API 501 error: ${error.message}"
            }
            return
        }
        error("$operation unexpectedly succeeded; expected API 501")
    }
}

private class RecordingSdkUpdateListener : SdkUpdateListener {
    private val events = mutableListOf<SdkUpdateEvent>()

    override fun `onUpdate`(`event`: SdkUpdateEvent) {
        synchronized(events) {
            events.add(event)
        }
    }

    fun snapshot(): List<SdkUpdateEvent> =
        synchronized(events) {
            events.toList()
        }
}
