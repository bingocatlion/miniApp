package co.mp.sdk.examples

import androidx.test.ext.junit.runners.AndroidJUnit4
import co.mp.sdk.AuthManager
import co.mp.sdk.FileClient
import co.mp.sdk.FileManager
import co.mp.sdk.MessagingClient
import co.mp.sdk.SdkException
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * Device smoke tests for manual release checklist.
 *
 * These tests validate that auth/file/messaging APIs can be invoked on a real
 * Android runtime and either succeed or fail with typed SDK errors.
 */
@RunWith(AndroidJUnit4::class)
class AndroidSdkFlowsInstrumentationTest {
    private fun assertInvocable(result: Result<*>) {
        assertTrue(
            "Expected success or SdkException, got=${result.exceptionOrNull()}",
            result.isSuccess || result.exceptionOrNull() is SdkException,
        )
    }

    @Test
    fun authenticationFlowSmoke() = runBlocking {
        val auth = AuthManager("http://127.0.0.1:1")
        try {
            assertInvocable(runCatching { auth.`login`("demo-user", "demo-pass") })
            assertInvocable(runCatching { auth.`refreshToken`() })
            assertInvocable(runCatching { auth.`logout`() })
        } finally {
            auth.close()
        }
    }

    @Test
    fun fileUploadDownloadFlowSmoke() = runBlocking {
        val auth = AuthManager("http://127.0.0.1:1")
        val fileClient = FileClient("http://127.0.0.1:1", auth)
        val fileManager = FileManager.create(fileClient)
        try {
            assertInvocable(
                runCatching {
                    fileManager.`uploadLargeFile`(
                        "hello-from-android".encodeToByteArray(),
                        "demo.txt",
                        null,
                    )
                },
            )
            assertInvocable(runCatching { fileManager.`downloadFile`("demo-file-id", null) })
        } finally {
            fileManager.close()
            fileClient.close()
            auth.close()
        }
    }

    @Test
    fun messagingFlowSmoke() = runBlocking {
        val auth = AuthManager("http://127.0.0.1:1")
        val messaging = MessagingClient.create("ws://127.0.0.1:1/ws", auth)
        try {
            assertInvocable(runCatching { messaging.`connect`() })
            assertInvocable(runCatching { messaging.`sendMessage`("hello", "demo-recipient") })
            assertInvocable(runCatching { messaging.`disconnect`() })
        } finally {
            messaging.close()
            auth.close()
        }
    }
}
