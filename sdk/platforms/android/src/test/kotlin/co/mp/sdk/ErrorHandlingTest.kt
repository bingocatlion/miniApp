package co.mp.sdk

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder

class ErrorHandlingTest {
    @Test
    fun `sdk exception hierarchy is usable`() {
        val localFailure = PlatformRequestFailure(1000, "error.general", "fixture", null, false, null, "R0")
        val errors: List<SdkException> =
            listOf(
                SdkException.NetworkException(localFailure.copy(displayMessage = "net")),
                SdkException.AuthenticationException(localFailure.copy(displayMessage = "auth")),
                SdkException.FileOperationException(localFailure.copy(displayMessage = "file")),
                SdkException.InvalidInput(localFailure.copy(displayMessage = "input")),
                SdkException.OperationCancelled(localFailure.copy(displayMessage = "cancel")),
                SdkException.StorageException(localFailure.copy(displayMessage = "storage")),
                SdkException.Timeout(localFailure.copy(displayMessage = "timeout")),
            )

        assertEquals(7, errors.size)
        assertTrue(errors.all { it.message?.isNotEmpty() == true })
    }

    @Test
    fun `enum states cover expected values`() {
        assertTrue(AuthStatus.values().contains(AuthStatus.NOT_AUTHENTICATED))
        assertTrue(AuthStatus.values().contains(AuthStatus.AUTHENTICATED))
        assertTrue(ConnectionState.values().contains(ConnectionState.DISCONNECTED))
        assertTrue(ConnectionState.values().contains(ConnectionState.CONNECTED))
        assertTrue(ConnectionState.values().contains(ConnectionState.ERROR))
    }

    @Test
    fun `sdk error ABI tag 17 decodes backend 501 explicitly`() {
        val failure = PlatformRequestFailure(
            501, "error.general", "Backend API error: 501", "fixture-501", false, null, "R0",
        )
        val buffer = ByteBuffer.allocate(
            4 + FfiConverterTypePlatformRequestFailure.allocationSize(failure).toInt(),
        ).order(ByteOrder.BIG_ENDIAN)
        buffer.putInt(17)
        FfiConverterTypePlatformRequestFailure.write(failure, buffer)
        buffer.flip()

        val decoded = FfiConverterTypeSdkError.read(buffer) as SdkException.ApiError501

        assertEquals("ApiError501", decoded::class.simpleName)
        assertEquals(501, decoded.failure.code)
        assertEquals("Backend API error: 501", decoded.failure.displayMessage)
        assertEquals("fixture-501", decoded.failure.requestId)
    }
}
