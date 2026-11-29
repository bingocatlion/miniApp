package co.mp.sdk

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File

@RunWith(AndroidJUnit4::class)
class RealBackendDifferenceHarnessInstrumentedTest {
    @Test
    fun appFacingDifferenceHarnessRecoversOfflineHistoryAgainstRealBackend() {
        val args = InstrumentationRegistry.getArguments()
        val config =
            RealBackendDifferenceHarnessConfig(
                apiEndpoint = required(args, "apiEndpoint"),
                appId = required(args, "appId").toLong(),
                receiverUserId = required(args, "receiverUserId").toLong(),
                senderUserId = required(args, "senderUserId").toLong(),
                receiverAuthJson = required(args, "receiverAuthJson"),
                storageDir = writableStorageDir(required(args, "storageDir")),
                expectedText = required(args, "expectedText"),
                tooLongPtsTotalLimit = optionalInt(args, "tooLongPtsTotalLimit", 1),
                e2eeChatId = optionalLong(args, "e2eeChatId", 7006L),
                requireE2eeQtsFailureMetrics = args.getString("smokeMode") == "e2ee_qts_decrypt_failure_metrics",
                requireModeration501 = args.getString("smokeMode") == "moderation_501",
                requireAuthorizationTtl = args.getString("smokeMode") == "authorization_ttl",
                requireInitConnectionForbidden = args.getString("smokeMode") == "init_connection_501",
                requireTooLongListener = args.getString("smokeMode") == "offline_difference_too_long_listener",
            )

        val result = runBlocking { RealBackendDifferenceHarness.run(config) }

        assertEquals(config.senderUserId, result.peerId)
        assertEquals(config.expectedText, result.text)
        if (config.requireE2eeQtsFailureMetrics) {
            val before = result.e2eeMetricsBefore
                ?: error("missing e2ee metrics before snapshot")
            val after = result.e2eeMetricsAfter
                ?: error("missing e2ee metrics after snapshot")
            assertEquals(before.e2eeSyncBatchTotal, after.e2eeSyncBatchTotal)
            assertTrue(after.e2eeSyncRollbackTotal > before.e2eeSyncRollbackTotal)
            assertTrue(after.decryptFailureTotal > before.decryptFailureTotal)
            return
        }
        if (config.requireModeration501) {
            assertTrue(result.moderation501Verified)
            println("android_real_backend_moderation_501_harness ok: channel_id=7001 message_id=1")
            return
        }
        if (config.requireAuthorizationTtl) {
            assertTrue(result.authorizationTtlVerified)
            println("android_real_backend_authorization_ttl_harness ok: authorization_ttl_days=30 response_bool=true authorization_ttl_days=0 rejected_locally=true")
            return
        }
        if (config.requireInitConnectionForbidden) {
            assertTrue(result.initConnectionForbiddenVerified)
            println("android_real_backend_init_connection_403_harness ok")
            return
        }
        assertEquals("rusqlite", result.backendName)
        assertTrue(result.holeOpenTotal > 0UL)
        assertEquals(0UL, result.historyFetchTotal)
        if (config.requireTooLongListener) {
            assertTrue(result.recoveryEvents.contains("history_invalidated"))
            assertTrue(result.recoveryEvents.contains("database_rebuilt"))
            assertTrue(result.recoveryEvents.contains("sync_completed"))
        } else {
            assertTrue(result.messageId?.isNotBlank() == true)
            assertTrue(result.holeCloseTotal > 0UL)
        }
    }

    private fun required(args: android.os.Bundle, key: String): String =
        args.getString(key)?.takeIf { it.isNotBlank() }
            ?: error("missing instrumentation argument: $key")

    private fun optionalInt(args: android.os.Bundle, key: String, defaultValue: Int): Int =
        args.getString(key)?.takeIf { it.isNotBlank() }?.toInt() ?: defaultValue

    private fun optionalLong(args: android.os.Bundle, key: String, defaultValue: Long): Long =
        args.getString(key)?.takeIf { it.isNotBlank() }?.toLong() ?: defaultValue

    /** Fresh, app-writable SDK storage directory (storage_path is a directory, not a db file). */
    private fun writableStorageDir(rawPath: String): String {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val filesDir = instrumentation.targetContext.filesDir
        val requested = File(rawPath)
        val resolved =
            if (rawPath.startsWith("/data/local/tmp/")) {
                File(filesDir, requested.name)
            } else {
                requested
            }
        if (resolved.exists()) {
            resolved.deleteRecursively()
        }
        resolved.mkdirs()
        return resolved.absolutePath
    }
}
