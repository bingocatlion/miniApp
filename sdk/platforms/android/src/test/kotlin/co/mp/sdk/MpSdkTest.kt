package co.mp.sdk

import org.junit.Assert.assertNotNull
import org.junit.Test

class MpSdkTest {
    @Test
    fun `constructor signatures are available`() {
        val localFileFactory: suspend (String) -> FileManager = FileManager.Companion::openLocal
        val upload: suspend (AppSession, String, String, ByteArray) -> String = AppSession::uploadFile
        val messagingFactory: suspend (String, StorageBackendType?, String?) -> MessagingClient =
            MessagingClient.Companion::forWire2
        val platformBuilder: (MpConfig, PlatformDeviceSigner) -> MpSdkBuilder = ::MpSdkBuilder

        assertNotNull(localFileFactory)
        assertNotNull(upload)
        assertNotNull(messagingFactory)
        assertNotNull(platformBuilder)
    }

    @Test
    fun `enums expose expected names`() {
        assertNotNull(FileTransferStatus.COMPLETED.name)
        assertNotNull(ConnectionState.CONNECTED.name)
        assertNotNull(StorageBackendType.MEMORY.name)
    }
}
