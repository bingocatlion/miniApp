package co.mp.sdk

import android.os.Build
import android.os.Bundle
import android.system.Os
import android.util.Log
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import driveImPlatformProbe
import fixtureBytes
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.bouncycastle.crypto.params.Ed25519PrivateKeyParameters
import org.bouncycastle.crypto.signers.Ed25519Signer
import org.json.JSONObject
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.UUID

@RunWith(AndroidJUnit4::class)
class AndroidImPlatformProbeTest {
    /** Runs two independent SDK hosts under ART with one controller connection per host. */
    @Test
    fun runAndroidHosts() = runBlocking(Dispatchers.IO) {
        check(Build.VERSION.SDK_INT >= 23) { "The Android IM fixture requires Keystore API 23" }
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val session = File(context.cacheDir, "mp-android-im-${UUID.randomUUID()}")
        check(session.mkdir()) { "Could not create Android IM test storage" }
        val rootCertificate = File(session, "fixture-ca.pem")
        val trustLock = Any()
        val oldTrust = Os.getenv("SSL_CERT_FILE")

        try {
            ServerSocket(0, 2, InetAddress.getByName("127.0.0.1")).use { listener ->
                listener.soTimeout = 60_000
                instrumentation.sendStatus(2, Bundle().apply {
                    putString("MP_ANDROID_IM_PROBE_PORT", listener.localPort.toString())
                })
                coroutineScope {
                    repeat(2) { index ->
                        val socket = listener.accept().apply { soTimeout = 60_000 }
                        launch {
                            try {
                                socket.use { connection ->
                                    val storage = File(session, "host-$index")
                                    val namespace = "${session.name}/host-$index"
                                    serveHost(connection, storage, namespace, KeystoreSecureStorage(context)) { certificate ->
                                        synchronized(trustLock) {
                                            // The test trust file is scoped to this instrumentation process.
                                            if (rootCertificate.exists()) {
                                                check(rootCertificate.readText() == certificate)
                                            } else {
                                                rootCertificate.writeText(certificate)
                                                Os.setenv("SSL_CERT_FILE", rootCertificate.absolutePath, true)
                                            }
                                        }
                                    }
                                }
                            } catch (failure: Throwable) {
                                Log.e("AndroidImPlatformProbe", "Android IM host fixture failed", failure)
                                listener.close()
                                throw failure
                            }
                        }
                    }
                }
            }
        } finally {
            if (oldTrust == null) Os.unsetenv("SSL_CERT_FILE") else Os.setenv("SSL_CERT_FILE", oldTrust, true)
            session.deleteRecursively()
        }
    }

    /** Provisions one Wire2 key and runs one SDK instance until the controller closes it. */
    private suspend fun serveHost(
        connection: Socket,
        storage: File,
        namespace: String,
        secrets: KeystoreSecureStorage,
        trustCertificate: (String) -> Unit,
    ) {
        val reader = connection.getInputStream().bufferedReader()
        val writer = connection.getOutputStream().bufferedWriter()
        val fixture = JSONObject(checkNotNull(reader.readLine()))
        trustCertificate(fixture.getString("tls_certificate"))
        val provisioned = fixture.fixtureBytes("noise_key")
        try {
            secrets.put(namespace, "wire2-noise-key", provisioned)
            val noise = checkNotNull(secrets.get(namespace, "wire2-noise-key"))
            try {
                driveImPlatformProbe(
                    fixture, storage, noise, enrolledSigner(fixture), "ANDROID",
                    { checkNotNull(reader.readLine()) { "Android IM controller disconnected" } },
                    { frame ->
                        writer.write(frame)
                        writer.newLine()
                        writer.flush()
                    },
                )
            } finally {
                noise.fill(0)
            }
        } finally {
            provisioned.fill(0)
            secrets.delete(namespace, "wire2-noise-key")
        }
    }

    /** Uses the fixture's enrolled Ed25519 identity in the Android credential callback. */
    private fun enrolledSigner(fixture: JSONObject): PlatformDeviceSigner {
        val seed = fixture.fixtureBytes("signer_seed")
        val key = try {
            Ed25519PrivateKeyParameters(seed, 0)
        } finally {
            seed.fill(0)
        }
        return object : PlatformDeviceSigner {
            override fun signDevice(input: ByteArray): ByteArray = Ed25519Signer().run {
                init(true, key)
                update(input, 0, input.size)
                generateSignature()
            }
        }
    }
}
