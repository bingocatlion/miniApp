package co.mp.sdk

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class GeneratedBindingsTest {
    @Test
    fun `platform IM binding exposes suspend host entry points`() {
        val signatures = mapOf(
            "MpSdkBuilder" to "build",
            "MpSdk" to "bindApp",
            "AppSession" to "im",
        )
        for ((className, methodName) in signatures) {
            val binding = Class.forName("co.mp.sdk.$className", false, javaClass.classLoader)
            assertTrue(
                "$className.$methodName must be generated as suspend",
                binding.methods.any {
                    it.name == methodName &&
                        it.parameterTypes.lastOrNull() == kotlin.coroutines.Continuation::class.java
                },
            )
        }
    }

    @Test
    fun `top level bindings are reachable`() {
        val versionFn: () -> String = ::sdkVersion
        val shaFn: () -> String = ::sdkGitSha
        val createClientFn: (SdkConfig) -> SdkClient = ::`createClient`

        assertNotNull(versionFn)
        assertNotNull(shaFn)
        assertNotNull(createClientFn)
    }

    @Test
    fun `no pointer constructors exist for test doubles`() {
        val sdkClient = SdkClient(NoPointer)
        val authManager = AuthManager(NoPointer)
        val fileClient = FileClient(NoPointer)
        val fileManager = FileManager(NoPointer)
        val messagingClient = MessagingClient(NoPointer)

        assertNotNull(sdkClient)
        assertNotNull(authManager)
        assertNotNull(fileClient)
        assertNotNull(fileManager)
        assertNotNull(messagingClient)
    }

    @Test
    fun `messaging storage runtime api surface is reachable`() {
        val constructor:
            suspend (String, AuthManager, StorageBackendType?, String?) -> MessagingClient =
            MessagingClient.Companion::`newWithStorageConfig`
        val configure:
            suspend (MessagingClient, String, String, String?, StorageBackendType?, String?) -> Unit =
            MessagingClient::`configureProtocolRuntimeWithStorage`
        val backendName: suspend (MessagingClient) -> String =
            MessagingClient::`getUpdatesStorageBackendName`
        val holeMetrics: suspend (MessagingClient) -> HoleMetricsSnapshot =
            MessagingClient::`getHoleMetricsSnapshot`
        val e2eeMetrics: suspend (MessagingClient) -> E2eeMetricsSnapshot =
            MessagingClient::`getE2eeMetricsSnapshot`
        val zeroMetrics = HoleMetricsSnapshot(
            holeOpenTotal = 0UL,
            holeHitTotal = 0UL,
            holeCloseTotal = 0UL,
            historyFetchTotal = 0UL,
        )
        val zeroE2eeMetrics = E2eeMetricsSnapshot(
            e2eeSyncBatchTotal = 0UL,
            e2eeSyncRollbackTotal = 0UL,
            decryptFailureTotal = 0UL,
        )

        assertNotNull(constructor)
        assertNotNull(configure)
        assertNotNull(backendName)
        assertNotNull(holeMetrics)
        assertNotNull(e2eeMetrics)
        assertEquals(0UL, zeroMetrics.holeOpenTotal)
        assertEquals(0UL, zeroMetrics.holeHitTotal)
        assertEquals(0UL, zeroMetrics.holeCloseTotal)
        assertEquals(0UL, zeroMetrics.historyFetchTotal)
        assertEquals(0UL, zeroE2eeMetrics.e2eeSyncBatchTotal)
        assertEquals(0UL, zeroE2eeMetrics.e2eeSyncRollbackTotal)
        assertEquals(0UL, zeroE2eeMetrics.decryptFailureTotal)
    }

    @Test
    fun `sdk update listener recovery event surface is reachable`() {
        val setListener: suspend (SdkClient, SdkUpdateListener?) -> Unit =
            SdkClient::`setUpdateListener`
        val receivedEvents = mutableListOf<SdkUpdateEvent>()
        val listener = object : SdkUpdateListener {
            override fun `onUpdate`(`event`: SdkUpdateEvent) {
                receivedEvents.add(event)
            }
        }
        val historyInvalidated = SdkUpdateEvent(
            kind = "history_invalidated",
            payloadJson = """{"peer_id":42,"reason":"updates_too_long_rebuild"}""",
        )
        val encryptedSessionGap = SdkUpdateEvent(
            kind = "encrypted_session_gap",
            payloadJson = """{"chat_id":77,"from_qts":5,"to_qts":8}""",
        )

        listener.`onUpdate`(historyInvalidated)
        listener.`onUpdate`(encryptedSessionGap)

        assertNotNull(setListener)
        assertEquals(2, receivedEvents.size)
        assertEquals("history_invalidated", receivedEvents[0].kind)
        assertTrue(receivedEvents[0].payloadJson.contains("updates_too_long_rebuild"))
        assertEquals("encrypted_session_gap", receivedEvents[1].kind)
        assertTrue(receivedEvents[1].payloadJson.contains("from_qts"))
    }

    @Test
    fun `models from generated bindings can be instantiated`() {
        val config = TestFixtures.sdkConfig()
        val token = TestFixtures.authToken()
        val session = TestFixtures.sessionInfo()
        val message = TestFixtures.message()
        val operation = TestFixtures.fileOperation()

        assertEquals("https://api.example.com", config.apiEndpoint)
        assertEquals("access-token", token.accessToken)
        assertEquals("tester", session.username)
        assertEquals("alice", message.sender)
        assertTrue(operation.isResumable)
    }
}
