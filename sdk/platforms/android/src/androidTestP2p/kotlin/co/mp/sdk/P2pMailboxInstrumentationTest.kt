package co.mp.sdk

import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class P2pMailboxInstrumentationTest {
    @Test
    fun p2pMailboxModelIsUsableOnAndroid() {
        val mailboxSummary =
            P2pMailboxSyncSummary(
                pulledCount = 2UL,
                ackedCount = 1UL,
                deletedItemIds = listOf("mailbox-item-1"),
                missingItemIds = listOf("mailbox-item-2"),
            )

        assertEquals(2UL, mailboxSummary.pulledCount)
        assertEquals(1UL, mailboxSummary.ackedCount)
        assertEquals(listOf("mailbox-item-1"), mailboxSummary.deletedItemIds)
        assertEquals(listOf("mailbox-item-2"), mailboxSummary.missingItemIds)
    }
}
