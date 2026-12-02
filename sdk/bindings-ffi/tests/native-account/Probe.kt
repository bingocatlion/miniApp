import co.mp.sdk.*
import java.security.KeyPairGenerator
import java.security.Signature
import kotlinx.coroutines.runBlocking

private class DeviceSigner : PlatformDeviceSigner {
    val key = KeyPairGenerator.getInstance("Ed25519").generateKeyPair()

    override fun signDevice(input: ByteArray): ByteArray = Signature.getInstance("Ed25519").run {
        initSign(key.private)
        update(input)
        sign()
    }
}

/** Writes a control marker without printing any code received from the fixture. */
private fun control(operation: String) {
    println("native-account-control:$operation")
    System.out.flush()
}

/** Reads the next fixture response through the private standard input pipe. */
private fun fixtureReply(operation: String): String {
    control(operation)
    return readln()
}

/** Checks the service's numeric result through the actual UniFFI exception. */
private suspend fun expectPlatformCode(wanted: Int, operation: suspend () -> Any) {
    try {
        operation()
        error("expected a native account platform rejection")
    } catch (error: NativeAccountException.Platform) {
        check(error.code == wanted)
    }
}

fun main(arguments: Array<String>) = runBlocking {
    val liveOrigin = System.getenv("MP_TEST_NATIVE_DIST_ORIGIN")
    val live = liveOrigin != null
    val base = liveOrigin ?: arguments[0]
    val storage = System.getenv("MP_TEST_NATIVE_STORAGE") ?: arguments[1]
    val appId = System.getenv("MP_TEST_NATIVE_APP") ?: "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ"
    val loginId = System.getenv("MP_TEST_NATIVE_CONTACT") ?: "fixture@example.org"
    val password = System.getenv("MP_TEST_NATIVE_PASSWORD") ?: "fixture-password"
    val signer = DeviceSigner()
    val config = MpConfig(
        hostKey = System.getenv("MP_TEST_NATIVE_HOST_KEY") ?: "hk_" + "A".repeat(24),
        hostSecret = System.getenv("MP_TEST_NATIVE_HOST_SECRET") ?: "A".repeat(43),
        baseUrl = base, authIssuer = System.getenv("MP_TEST_NATIVE_AUTH_ORIGIN"),
        storageRoot = storage, deviceId = "native-account-probe", platform = "android",
        devicePublicKey = signer.key.public.encoded.takeLast(32).toByteArray(), virtualFilePrefix = null,
    )
    MpSdkBuilder.forNativeAccount(config, signer).use { builder ->
        builder.build().use { sdk ->
            if (!live) {
                expectPlatformCode(1005) { sdk.requestNativeOtp(loginId, NativeOtpPurpose.REGISTER) }
            }
            expectPlatformCode(1302) { sdk.bindNativeApp(appId, "invalid") }
            val firstLaunch = if (live) sdk.prepareLaunch(appId) else null
            if (firstLaunch != null) {
                check(firstLaunch.allowed)
                expectPlatformCode(9011) { sdk.bindNativeApp(appId, checkNotNull(firstLaunch.ticket)) }
            }
            check(sdk.requestNativeOtp(loginId, NativeOtpPurpose.REGISTER) == 600UL)
            val registrationCode = if (live) fixtureReply("code") else "012345"
            val registered = sdk.registerNativeAccount(loginId, NativeLoginIdKind.EMAIL, password, registrationCode)
            if (!live) check(registered == "mp_usr_01K99YKXYVF3ER0CQ2VP4SH0ZZ")
            val launch = firstLaunch ?: sdk.prepareLaunch(appId)
            check(launch.allowed)
            val ticket = checkNotNull(launch.ticket)
            sdk.bindNativeApp(appId, ticket).use { bound ->
                check(bound.userRef() == registered)
                sdk.onHostLogout()
                try {
                    bound.userRef()
                    error("logged-out application remains bound")
                } catch (_: SdkException) {}
            }
            try {
                sdk.verifyLaunchTicket(ticket, appId)
                error("logged-out launch ticket remains active")
            } catch (_: SdkException) {}
            expectPlatformCode(1302) { sdk.bindNativeApp(appId, ticket) }

            if (live) {
                check(sdk.loginNativeAccount(loginId, NativeLoginProof.Password(password)) == registered)
                sdk.onHostLogout()
                for (code in listOf(1100, 1100, 1100, 1100, 1104)) {
                    expectPlatformCode(code) {
                        sdk.loginNativeAccount(loginId, NativeLoginProof.Password("invalid-fixture-password"))
                    }
                }
            }
            expectPlatformCode(1104) { sdk.loginNativeAccount(loginId, NativeLoginProof.Password(password)) }
            if (live) {
                expectPlatformCode(1005) { sdk.requestNativeOtp(loginId, NativeOtpPurpose.LOGIN) }
                check(fixtureReply("age-registration") == "ready")
            }
            check(sdk.requestNativeOtp(loginId, NativeOtpPurpose.LOGIN) == 600UL)
            val loginCode = if (live) fixtureReply("code") else "032145"
            val authenticated = sdk.loginNativeAccount(loginId, NativeLoginProof.Otp(loginCode))
            check(authenticated == registered)
            sdk.onHostLogout()
            check("\"account\":\"unbound\"" in sdk.readinessJson())
            sdk.shutdown()
            if (live) control("user:$authenticated")
        }
    }
}
