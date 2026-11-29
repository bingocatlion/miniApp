package co.mp.sdk

import androidx.test.ext.junit.runners.AndroidJUnit4
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class MessagingInstrumentationTest {
    @Test
    fun scopedHistoryMetricsAndRecoveryBindingsAreReachableOnAndroid() = runBlocking {
        val authManager = AuthManager("https://api.example.com")
        val messagingClient = MessagingClient.create("https://api.example.com", authManager)
        val scopedHistory:
            suspend (MessagingClient, UInt, String?, String?) -> List<Message> =
            MessagingClient::`getMessageHistoryWithCursor`
        val holeMetrics: suspend (MessagingClient) -> HoleMetricsSnapshot =
            MessagingClient::`getHoleMetricsSnapshot`
        val e2eeMetrics: suspend (MessagingClient) -> E2eeMetricsSnapshot =
            MessagingClient::`getE2eeMetricsSnapshot`

        assertNotNull(messagingClient)
        assertNotNull(scopedHistory)
        assertNotNull(holeMetrics)
        assertNotNull(e2eeMetrics)

        val zeroHoleMetrics =
            HoleMetricsSnapshot(
                holeOpenTotal = 0UL,
                holeHitTotal = 0UL,
                holeCloseTotal = 0UL,
                historyFetchTotal = 0UL,
            )
        val zeroE2eeMetrics =
            E2eeMetricsSnapshot(
                e2eeSyncBatchTotal = 0UL,
                e2eeSyncRollbackTotal = 0UL,
                decryptFailureTotal = 0UL,
            )

        assertEquals(0UL, zeroHoleMetrics.holeOpenTotal)
        assertEquals(0UL, zeroHoleMetrics.holeHitTotal)
        assertEquals(0UL, zeroHoleMetrics.holeCloseTotal)
        assertEquals(0UL, zeroHoleMetrics.historyFetchTotal)
        assertEquals(0UL, zeroE2eeMetrics.e2eeSyncBatchTotal)
        assertEquals(0UL, zeroE2eeMetrics.e2eeSyncRollbackTotal)
        assertEquals(0UL, zeroE2eeMetrics.decryptFailureTotal)
    }

    @Test
    fun recoveryListenerAndP2pMailboxModelsAreUsableOnAndroid() {
        val receivedEvents = mutableListOf<SdkUpdateEvent>()
        val listener =
            object : SdkUpdateListener {
                override fun `onUpdate`(`event`: SdkUpdateEvent) {
                    receivedEvents.add(event)
                }
            }
        val historyInvalidated =
            SdkUpdateEvent(
                kind = "history_invalidated",
                payloadJson =
                    """{"kind":"history_invalidated","peer_type":1,"peer_id":42,"min_id":1,"max_id":99,"reason":"local_history_rebuilt"}""",
            )
        val encryptedSessionGap =
            SdkUpdateEvent(
                kind = "encrypted_session_gap",
                payloadJson =
                    """{"kind":"encrypted_session_gap","chat_id":77,"from_qts":5,"to_qts":8,"reason":"qts_gap_detected"}""",
            )
        val mailboxSummary =
            P2pMailboxSyncSummary(
                pulledCount = 2UL,
                ackedCount = 1UL,
                deletedItemIds = listOf("mailbox-item-1"),
                missingItemIds = listOf("mailbox-item-2"),
            )

        listener.`onUpdate`(historyInvalidated)
        listener.`onUpdate`(encryptedSessionGap)

        assertEquals(2, receivedEvents.size)
        assertEquals("history_invalidated", receivedEvents[0].kind)
        assertTrue(receivedEvents[0].payloadJson.contains("local_history_rebuilt"))
        assertEquals("encrypted_session_gap", receivedEvents[1].kind)
        assertTrue(receivedEvents[1].payloadJson.contains("qts_gap_detected"))
        assertEquals(2UL, mailboxSummary.pulledCount)
        assertEquals(1UL, mailboxSummary.ackedCount)
        assertEquals(listOf("mailbox-item-1"), mailboxSummary.deletedItemIds)
        assertEquals(listOf("mailbox-item-2"), mailboxSummary.missingItemIds)
    }
}
