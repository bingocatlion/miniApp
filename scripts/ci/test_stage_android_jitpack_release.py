"""Test the Android JitPack handoff against a release artifact fixture."""

from io import BytesIO
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZipFile

from stage_android_jitpack_release import stage_release
from verify_android_aar import ABI_ELF, HOST_CLASSES, HOST_SYMBOLS


class AndroidJitPackReleaseTests(unittest.TestCase):
    """Check that a tagged checkout installs the verified AAR and its POM."""

    def setUp(self):
        """Create a synthetic release with the required ABI headers and modeled exports."""
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.aar = self.root / "sdk.aar"
        classes = BytesIO()
        with ZipFile(classes, "w") as jar:
            for name in HOST_CLASSES:
                jar.writestr(f"co/mp/sdk/{name}.class", b"")
        with ZipFile(self.aar, "w") as archive:
            archive.writestr("classes.jar", classes.getvalue())
            for abi, (elf_class, machine) in ABI_ELF.items():
                header = b"\x7fELF" + bytes((elf_class, 1)) + bytes(10) + struct.pack("<HH", 3, machine)
                archive.writestr(f"jni/{abi}/libmp_sdk_ffi.so", header)
        self.bindings = self.root / "MpSdk.kt"
        self.bindings.write_text(
            "\n".join(f"fun {symbol}()" for symbol in HOST_SYMBOLS)
            + "\npublic interface MpSdkBuilderInterface {\n    suspend fun `build`(): MpSdk\n}\n"
            + "public interface MpSdkInterface {\n    suspend fun `bindApp`(appId: String): AppSession\n}\n"
        )
        self.nm = self.root / "llvm-nm"
        self.nm.write_text("#!/bin/sh\nprintf '%s\\n' " + " ".join(sorted(HOST_SYMBOLS)) + "\n")
        self.nm.chmod(0o755)
        self.pom = self.root / "pom.xml"
        self.pom.write_text(
            '<project xmlns="http://maven.apache.org/POM/4.0.0">\n'
            '  <!-- This module was also published with a richer model, Gradle metadata, -->\n'
            '  <!-- do_not_remove: published-with-gradle-metadata -->\n'
            '  <modelVersion>4.0.0</modelVersion>\n'
            '  <groupId>co.mp</groupId><artifactId>mp-sdk</artifactId>\n'
            '  <version>0.1.0</version><packaging>aar</packaging>\n'
            '  <dependencies><dependency><groupId>net.java.dev.jna</groupId><artifactId>jna</artifactId>'
            '<version>5.14.0</version><type>aar</type><scope>runtime</scope></dependency></dependencies>\n'
            '</project>\n'
        )
        self.output = self.root / "jitpack"
        self.repository = self.root / "maven"

    def install(self, tag):
        """Run the same installer JitPack will invoke in the generated checkout."""
        return subprocess.run(
            [sys.executable, "install.py", tag, "--maven-repository", str(self.repository)],
            cwd=self.output,
            capture_output=True,
            text=True,
        )

    def test_tagged_checkout_installs_the_exact_aar_and_a_standalone_pom(self):
        """Keep the binary and dependency types intact when the consumer uses Maven metadata."""
        stage_release(self.aar, self.pom, self.bindings, str(self.nm), "0.1.0", self.output)
        self.assertIn('python3 install.py "$VERSION"', (self.output / "jitpack.yml").read_text())
        result = self.install("0.1.0")
        self.assertEqual(result.returncode, 0, result.stderr)
        publication = self.repository / "co/mp/mp-sdk/0.1.0"
        self.assertEqual((publication / "mp-sdk-0.1.0.aar").read_bytes(), self.aar.read_bytes())
        pom = (publication / "mp-sdk-0.1.0.pom").read_text()
        self.assertIn("<type>aar</type><scope>runtime</scope>", pom)
        self.assertNotIn("published-with-gradle-metadata", pom)
        self.assertEqual(self.install("0.1.0").returncode, 0)

    def test_rejects_a_different_tag_and_tampered_artifact_without_installing(self):
        """A tag mismatch or damaged upload cannot install half of the release."""
        stage_release(self.aar, self.pom, self.bindings, str(self.nm), "0.1.0", self.output)
        rejected_tag = self.install("0.1.1")
        self.assertNotEqual(rejected_tag.returncode, 0)
        self.assertIn("Expected JitPack tag 0.1.0, found 0.1.1", rejected_tag.stderr)
        (self.output / "mp-sdk.aar").write_bytes(b"corrupt")
        rejected_artifact = self.install("0.1.0")
        self.assertNotEqual(rejected_artifact.returncode, 0)
        self.assertIn("Checksum mismatch for mp-sdk.aar", rejected_artifact.stderr)
        self.assertFalse((self.repository / "co/mp/mp-sdk/0.1.0").exists())

    def test_staging_leaves_no_release_if_the_aar_lacks_supported_abis(self):
        """Keep the three-ABI gate in the actual CI staging path."""
        with ZipFile(self.aar, "w") as archive:
            archive.writestr("jni/arm64-v8a/libmp_sdk_ffi.so", b"")
        with self.assertRaisesRegex(ValueError, "armeabi-v7a.*x86_64"):
            stage_release(self.aar, self.pom, self.bindings, str(self.nm), "0.1.0", self.output)
        self.assertFalse(self.output.exists())


if __name__ == "__main__":
    unittest.main()
