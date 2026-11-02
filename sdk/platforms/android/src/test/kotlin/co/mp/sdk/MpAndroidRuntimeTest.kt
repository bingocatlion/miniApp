package co.mp.sdk

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class MpAndroidRuntimeTest {
    @Test
    fun `runtime status represents successful initialization`() {
        val status = MpAndroidRuntime.statusForTest(
            initialized = true,
            alreadyInitialized = false,
            error = null,
        )

        assertTrue(status.initialized)
        assertFalse(status.alreadyInitialized)
        assertNull(status.error)
    }

    @Test
    fun `runtime status represents repeated initialization`() {
        val status = MpAndroidRuntime.statusForTest(
            initialized = true,
            alreadyInitialized = true,
            error = null,
        )

        assertTrue(status.initialized)
        assertTrue(status.alreadyInitialized)
        assertNull(status.error)
    }

    @Test
    fun `runtime status carries native initialization error`() {
        val status = MpAndroidRuntime.statusForTest(
            initialized = false,
            alreadyInitialized = false,
            error = "native initialization failed with code 1",
        )

        assertFalse(status.initialized)
        assertFalse(status.alreadyInitialized)
        assertEquals("native initialization failed with code 1", status.error)
    }
}
