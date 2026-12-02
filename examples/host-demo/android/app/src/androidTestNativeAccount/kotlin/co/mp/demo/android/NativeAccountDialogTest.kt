package co.mp.demo.android

import android.content.Intent
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.BySelector
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.Until
import co.mp.sdk.MpConfig
import co.mp.sdk.MpNativeAccountBinder
import co.mp.sdk.MpSdk
import co.mp.sdk.MpSdkBuilder
import co.mp.sdk.NativeAccountException
import co.mp.sdk.NativeLoginProof
import co.mp.sdk.PlatformDeviceSigner
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import org.bouncycastle.crypto.params.Ed25519PrivateKeyParameters
import org.bouncycastle.crypto.signers.Ed25519Signer
import org.json.JSONObject
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.net.InetSocketAddress
import java.net.Socket
import java.util.UUID
import java.util.regex.Pattern

@RunWith(AndroidJUnit4::class)
class NativeAccountDialogTest {
    /** Drives the SDK dialog through local Auth, delivery, and distribution on Android. */
    @Test
    fun authenticatesThroughTheTrustedAndroidDialog() = runBlocking(Dispatchers.IO) {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val port = InstrumentationRegistry.getArguments().getString("nativeAccountPort")!!.toInt()
        val activity = instrumentation.startActivitySync(
            Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK),
        ) as MainActivity
        val screen = Screen(UiDevice.getInstance(instrumentation), context.packageName)
        val storage = File(context.cacheDir, "native-auth-${UUID.randomUUID()}")
        try {
            Socket().use { socket ->
                socket.connect(InetSocketAddress("127.0.0.1", port), 5_000)
                socket.soTimeout = 10_000
                val input = socket.getInputStream().bufferedReader()
                val output = socket.getOutputStream().bufferedWriter()
                val fixture = JSONObject(checkNotNull(input.readLine()))
                val appId = fixture.getString("app_id")
                val contact = fixture.getString("contact")
                val password = fixture.getString("password")
                /** Writes fixture commands without logging credentials. */
                fun send(message: String) {
                    output.write(message)
                    output.newLine()
                    output.flush()
                }

                /** Requests an already delivered code or advances the fixture's cooldown. */
                fun reply(message: String): String {
                    send(message)
                    return checkNotNull(input.readLine())
                }

                buildAccountSdk(fixture, storage).use { sdk ->
                    try {
                        val binder = MpNativeAccountBinder(sdk)
                        expectCode(1302) { binder.bind(activity, appId, "invalid") }
                        check(!screen.hasContact())

                        val first = checkNotNull(sdk.prepareLaunch(appId).ticket)
                        val cancellation = async { expectCode(9003) { binder.bind(activity, appId, first) } }
                        screen.awaitContact()
                        screen.cancel()
                        cancellation.await()

                        val registration = async { binder.bind(activity, appId, first) }
                        screen.fillContact(contact)
                        screen.click("Register")
                        screen.fillPassword(password)
                        screen.click("Send code")
                        screen.awaitText("Verification code sent.")
                        screen.fillCode(reply("code"))
                        screen.click("Create account")
                        val user = registration.await().use { it.userRef() }
                        sdk.onHostLogout()
                        expectCode(1302) { binder.bind(activity, appId, first) }

                        val second = checkNotNull(sdk.prepareLaunch(appId).ticket)
                        val passwordLogin = async { binder.bind(activity, appId, second) }
                        screen.fillContact(contact)
                        screen.fillPassword(password)
                        screen.submit()
                        passwordLogin.await().use { check(it.userRef() == user) }
                        sdk.onHostLogout()

                        for (code in listOf(1100, 1100, 1100, 1100, 1104)) {
                            expectCode(code) {
                                sdk.loginNativeAccount(contact, NativeLoginProof.Password("invalid-fixture-password"))
                            }
                        }
                        val third = checkNotNull(sdk.prepareLaunch(appId).ticket)
                        val otpLogin = async { binder.bind(activity, appId, third) }
                        screen.fillContact(contact)
                        screen.fillPassword(password)
                        screen.submit()
                        screen.awaitText("A verification code is required.")
                        screen.click("Send code")
                        screen.awaitText("Too many requests. Try again later.")
                        check(reply("age-registration") == "ready")
                        screen.click("Send code")
                        screen.awaitText("Verification code sent.")
                        screen.fillCode(reply("code"))
                        screen.submit()
                        otpLogin.await().use { check(it.userRef() == user) }
                        sdk.onHostLogout()
                        send("user:$user")
                    } finally {
                        sdk.shutdown()
                    }
                }
            }
        } finally {
            instrumentation.runOnMainSync { activity.finish() }
            storage.deleteRecursively()
        }
    }

    /** Uses real device proof against the dedicated Auth fixture, with IM disabled on this instance. */
    private suspend fun buildAccountSdk(profile: JSONObject, storage: File): MpSdk {
        val key = Ed25519PrivateKeyParameters(ByteArray(32) { 114 }, 0)
        val config = MpConfig(
            hostKey = profile.getString("host_key"), hostSecret = profile.getString("host_secret"),
            baseUrl = profile.getString("base_url"), authIssuer = profile.getString("auth_issuer"),
            storageRoot = storage.absolutePath, deviceId = "native-account-dialog", platform = "android",
            devicePublicKey = key.generatePublicKey().encoded, virtualFilePrefix = null, im = null,
        )
        val signer = object : PlatformDeviceSigner {
            override fun signDevice(input: ByteArray): ByteArray = Ed25519Signer().run {
                init(true, key)
                update(input, 0, input.size)
                generateSignature()
            }
        }
        return MpSdkBuilder.forNativeAccount(config, signer).use { it.build() }
    }

    /** Verifies the exposed structured platform decision. */
    private suspend fun expectCode(code: Int, action: suspend () -> Any) {
        try {
            action()
            error("expected rejection $code")
        } catch (failure: NativeAccountException.Platform) {
            check(failure.code == code) { "expected $code, received ${failure.code}" }
        }
    }

    private class Screen(private val device: UiDevice, private val packageName: String) {
        private val contact = By.res(packageName, "mp_native_login_contact")
        private val password = By.res(packageName, "mp_native_login_password")
        private val code = By.res(packageName, "mp_native_login_code")

        fun awaitContact() { find(contact, "contact") }
        fun hasContact() = device.hasObject(contact)
        fun fillContact(value: String) { find(contact, "contact").text = value }
        fun fillPassword(value: String) { find(password, "password").text = value }
        fun fillCode(value: String) { find(code, "verification code").text = value }
        fun cancel() = find(By.res("android", "button2"), "cancel").click()
        fun submit() = find(By.res("android", "button1"), "submit").click()
        fun awaitText(label: String) { find(text(label), label) }
        fun click(label: String) = find(text(label), label).click()

        /** Waits for the corresponding accessible widget. */
        private fun find(selector: BySelector, name: String) = checkNotNull(device.wait(Until.findObject(selector), 5_000)) {
            "Missing Android control $name"
        }

        /** Android themes can display action labels in uppercase. */
        private fun text(label: String) = By.text(Pattern.compile(Pattern.quote(label), Pattern.CASE_INSENSITIVE))
    }
}
