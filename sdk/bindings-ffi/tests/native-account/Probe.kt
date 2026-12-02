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

fun main(arguments: Array<String>) = runBlocking {
    val (base, storage) = arguments.toList()
    val appId = "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ"
    val userRef = "mp_usr_01K99YKXYVF3ER0CQ2VP4SH0ZZ"
    val loginId = "fixture@example.org"
    val password = "fixture-password"
    val signer = DeviceSigner()
    val config = MpConfig(
        hostKey = "hk_" + "A".repeat(24), hostSecret = "A".repeat(43), baseUrl = base, authIssuer = null,
        storageRoot = storage, deviceId = "native-account-probe", platform = "android",
        devicePublicKey = signer.key.public.encoded.takeLast(32).toByteArray(), virtualFilePrefix = null,
    )
    MpSdkBuilder.forNativeAccount(config, signer).use { builder ->
        builder.build().use { sdk ->
            try {
                sdk.requestNativeOtp(loginId, NativeOtpPurpose.REGISTER)
                error("expected rate limit")
            } catch (error: NativeAccountException.Platform) {
                check(error.code == 1005)
            }
            check(sdk.requestNativeOtp(loginId, NativeOtpPurpose.REGISTER) == 600UL)
            check(sdk.registerNativeAccount(loginId, NativeLoginIdKind.EMAIL, password, "012345") == userRef)
            val launch = sdk.prepareLaunch(appId)
            sdk.bindApp(appId, BindOptions(checkNotNull(launch.ticket), null)).use { bound ->
                check(bound.userRef() == userRef)
                sdk.onHostLogout()
                try {
                    bound.userRef()
                    error("logged-out application remains bound")
                } catch (_: SdkException) {}
            }

            try {
                sdk.loginNativeAccount(loginId, NativeLoginProof.Password(password))
                error("expected OTP requirement")
            } catch (error: NativeAccountException.Platform) {
                check(error.code == 1104)
            }
            check(sdk.requestNativeOtp(loginId, NativeOtpPurpose.LOGIN) == 600UL)
            check(sdk.loginNativeAccount(loginId, NativeLoginProof.Otp("032145")) == userRef)
            sdk.onHostLogout()
            sdk.shutdown()
        }
    }
}
