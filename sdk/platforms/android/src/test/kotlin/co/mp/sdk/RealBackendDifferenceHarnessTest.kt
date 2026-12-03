package co.mp.sdk

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertThrows
import org.junit.Test

class RealBackendDifferenceHarnessTest {
    @Test
    fun `android app-facing real backend harness API shape is stable`() {
        val config =
            RealBackendDifferenceHarnessConfig(
                apiEndpoint = "ws://127.0.0.1:18082/ws/integrated",
                appId = 9L,
                receiverUserId = 42002L,
                senderUserId = 42001L,
                receiverAuthJson = """{"token":"receiver"}""",
                storageDir = "/tmp/android-sdk-storage",
                expectedText = "android-app-facing-difference",
            )
        val run:
            suspend (RealBackendDifferenceHarnessConfig) -> RealBackendDifferenceHarnessResult =
            RealBackendDifferenceHarness::run

        assertEquals(StorageBackendType.SQLITE, config.preferredStorageBackend)
        assertEquals(false, config.requireTooLongListener)
        assertEquals(1, config.tooLongPtsTotalLimit)
        assertNotNull(run)
    }

    @Test
    fun `android app-facing tooLong listener harness mode is stable`() {
        val config =
            RealBackendDifferenceHarnessConfig(
                apiEndpoint = "ws://127.0.0.1:18082/ws/integrated",
                appId = 9L,
                receiverUserId = 42002L,
                senderUserId = 42001L,
                receiverAuthJson = """{"token":"receiver"}""",
                storageDir = "/tmp/android-sdk-storage-too-long",
                expectedText = "android-app-facing-too-long-listener",
                tooLongPtsTotalLimit = 1,
                requireTooLongListener = true,
            )
        val result =
            RealBackendDifferenceHarnessResult(
                peerId = config.senderUserId,
                messageId = null,
                backendName = "rusqlite",
                holeOpenTotal = 1UL,
                holeHitTotal = 0UL,
                holeCloseTotal = 0UL,
                historyFetchTotal = 0UL,
                text = config.expectedText,
                recoveryEvents = listOf("history_invalidated", "database_rebuilt", "sync_completed"),
            )

        assertEquals(true, config.requireTooLongListener)
        assertEquals(1, config.tooLongPtsTotalLimit)
        assertEquals(null, result.messageId)
        assertEquals(3, result.recoveryEvents.size)
    }

    @Test
    fun `android app-facing E2EE failure metrics harness mode is stable`() {
        val config =
            RealBackendDifferenceHarnessConfig(
                apiEndpoint = "ws://127.0.0.1:18082/ws/integrated",
                appId = 9L,
                receiverUserId = 42002L,
                senderUserId = 42001L,
                receiverAuthJson = """{"token":"receiver"}""",
                storageDir = "/tmp/android-sdk-storage-e2ee-failure",
                expectedText = "unused-android-e2ee-failure",
                e2eeChatId = 7006L,
                requireE2eeQtsFailureMetrics = true,
            )
        val before =
            E2eeMetricsSnapshot(
                e2eeSyncBatchTotal = 0UL,
                e2eeSyncRollbackTotal = 0UL,
                decryptFailureTotal = 0UL,
            )
        val after =
            E2eeMetricsSnapshot(
                e2eeSyncBatchTotal = 0UL,
                e2eeSyncRollbackTotal = 1UL,
                decryptFailureTotal = 1UL,
            )
        val result =
            RealBackendDifferenceHarnessResult(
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
                syncReturnedError = true,
            )

        assertEquals(true, config.requireE2eeQtsFailureMetrics)
        assertEquals(7006L, config.e2eeChatId)
        assertEquals(before.e2eeSyncBatchTotal, after.e2eeSyncBatchTotal)
        assertEquals(1UL, result.e2eeMetricsAfter?.e2eeSyncRollbackTotal)
        assertEquals(1UL, result.e2eeMetricsAfter?.decryptFailureTotal)
        assertEquals(true, result.syncReturnedError)
        val rejection = assertThrows(PlatformImOpenException.EncryptionUnavailable::class.java) {
            runBlocking { RealBackendDifferenceHarness.run(config) }
        }
        assertEquals(9012, rejection.code)
    }
}
