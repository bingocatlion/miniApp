package co.mp.sdk

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class RealBackendPublicLogoutInstrumentedTest {
    @Test
    fun should_retainTokenOn503_and_clearTokenAfterSuccessfulBackendLogout() = runBlocking {
        val args = InstrumentationRegistry.getArguments()
        val mode = required(args, "smokeMode")
        check(mode == "public_logout_503" || mode == "public_logout_success") {
            "unsupported Android public Logout smoke mode: $mode"
        }

        val accessToken = required(args, "accessToken")
        val authManager = AuthManager.create(required(args, "apiEndpoint"))
        try {
            authManager.loginWithToken(accessToken)
            assertEquals(accessToken, authManager.getAccessToken())

            if (mode == "public_logout_503") {
                try {
                    authManager.logout()
                    throw AssertionError("Android App-facing Logout unexpectedly succeeded during Backend 503")
                } catch (error: SdkException) {
                    assertEquals(accessToken, authManager.getAccessToken())
                    println("android_real_backend_public_logout_503_harness ok: local_token_retained=true error=${error::class.simpleName}")
                }
                return@runBlocking
            }

            authManager.logout()
            assertEquals(null, authManager.getAccessToken())
            println("android_real_backend_public_logout_success_harness ok: local_token_cleared=true")
        } finally {
            authManager.close()
        }
    }

    private fun required(args: android.os.Bundle, key: String): String =
        args.getString(key)?.takeIf { it.isNotBlank() }
            ?: error("missing instrumentation argument: $key")
}
