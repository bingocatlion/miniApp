// Launch the generated Kotlin JVM binding in one host fixture process.
import co.mp.sdk.PlatformDeviceSigner
import java.nio.file.Files
import java.security.KeyFactory
import java.security.Signature
import java.security.spec.EdECPrivateKeySpec
import java.security.spec.NamedParameterSpec
import kotlinx.coroutines.runBlocking
import org.json.JSONObject

private class Signer(seed: ByteArray) : PlatformDeviceSigner {
    private val identity = KeyFactory.getInstance("Ed25519")
        .generatePrivate(EdECPrivateKeySpec(NamedParameterSpec.ED25519, seed))

    /** Signs the platform proof with the device enrolled by the isolated test. */
    override fun signDevice(input: ByteArray): ByteArray {
        val signature = Signature.getInstance("Ed25519")
        signature.initSign(identity)
        signature.update(input)
        return signature.sign()
    }
}

/** Runs the shared probe as a Kotlin JVM subprocess. */
fun main() = runBlocking {
    val fixture = JSONObject(readln())
    val storage = Files.createTempDirectory("mp-kotlin-im-probe-").toFile()
    try {
        driveImPlatformProbe(
            fixture,
            storage,
            fixture.fixtureBytes("noise_key"),
            Signer(fixture.fixtureBytes("signer_seed")),
            "KOTLIN",
            ::readln,
            System.out::println,
        )
    } finally {
        storage.deleteRecursively()
    }
}
