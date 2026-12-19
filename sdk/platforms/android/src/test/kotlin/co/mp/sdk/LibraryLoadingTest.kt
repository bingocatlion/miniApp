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
    fun `host storage root fixture is stable`() {
        val config = TestFixtures.platformConfig("/tmp/android-sdk")

        assertEquals("/tmp/android-sdk", config.storageRoot)
        assertEquals(32, config.devicePublicKey.size)
    }
}
