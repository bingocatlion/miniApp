package co.mp.sdk

import org.junit.Assert.assertNotNull
import org.junit.Test

class MpSdkTest {
    @Test
    fun `constructor signatures are available`() {
        val authCtor: (String) -> AuthManager = ::AuthManager
        val fileCtor: (String, AuthManager) -> FileClient = ::FileClient
        val messagingFactory: suspend (String, StorageBackendType?, String?) -> MessagingClient =
            MessagingClient.Companion::forWire2
        val platformBuilder: (MpConfig, PlatformDeviceSigner) -> MpSdkBuilder = ::MpSdkBuilder

        assertNotNull(authCtor)
        assertNotNull(fileCtor)
        assertNotNull(messagingFactory)
        assertNotNull(platformBuilder)
    }

    @Test
    fun `enums expose expected names`() {
        assertNotNull(AuthStatus.AUTHENTICATED.name)
        assertNotNull(ConnectionState.CONNECTED.name)
        assertNotNull(StorageBackendType.MEMORY.name)
    }
}
