package co.mp.sdk

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Test

class LibraryLoadingTest {
    @Test
    fun `sdk static function references compile`() {
        val versionFn: () -> String = ::sdkVersion
        val shaFn: () -> String = ::sdkGitSha

        assertNotNull(versionFn)
        assertNotNull(shaFn)
    }

    @Test
    fun `sdk config fixture is stable for tests`() {
        val config = TestFixtures.sdkConfig("/tmp/android-sdk")

        assertEquals("/tmp/android-sdk", config.storagePath)
        assertEquals(262_144u, config.chunkSize)
        assertEquals(3u, config.maxConcurrentUploads)
    }
}
