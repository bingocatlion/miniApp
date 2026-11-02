package co.mp.sdk

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder

class ErrorHandlingTest {
    @Test
    fun `sdk exception hierarchy is usable`() {
        val errors: List<SdkException> =
            listOf(
                SdkException.NetworkException("net"),
                SdkException.AuthenticationException("auth"),
                SdkException.FileOperationException("file"),
                SdkException.InvalidInput("input"),
                SdkException.OperationCancelled("cancel"),
                SdkException.StorageException("storage"),
                SdkException.Timeout("timeout"),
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
        val payload = "Backend API error: 501".toByteArray(Charsets.UTF_8)
        val buffer = ByteBuffer.allocate(4 + 4 + payload.size).order(ByteOrder.BIG_ENDIAN)
        buffer.putInt(17)
        buffer.putInt(payload.size)
        buffer.put(payload)
        buffer.flip()

        val decoded = FfiConverterTypeSdkError.read(buffer)

        assertEquals("ApiError501", decoded::class.simpleName)
        assertEquals("Backend API error: 501", decoded.message)
    }
}
