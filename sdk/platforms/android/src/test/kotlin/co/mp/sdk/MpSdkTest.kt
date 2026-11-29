package co.mp.sdk

import org.junit.Assert.assertNotNull
import org.junit.Test

class MpSdkTest {
    @Test
    fun `constructor signatures are available`() {
        val authCtor: (String) -> AuthManager = ::AuthManager
        val fileCtor: (String, AuthManager) -> FileClient = ::FileClient
        val messagingFactory: suspend (String, AuthManager) -> MessagingClient =
            MessagingClient.Companion::create
        val createClientFn: (SdkConfig) -> SdkClient = ::`createClient`

        assertNotNull(authCtor)
        assertNotNull(fileCtor)
        assertNotNull(messagingFactory)
        assertNotNull(createClientFn)
    }

    @Test
    fun `enums expose expected names`() {
        assertNotNull(AuthStatus.AUTHENTICATED.name)
        assertNotNull(ConnectionState.CONNECTED.name)
        assertNotNull(StorageBackendType.MEMORY.name)
    }
}
