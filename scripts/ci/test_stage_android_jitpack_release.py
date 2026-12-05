"""Test the Android JitPack handoff against a release artifact fixture."""

from hashlib import sha256
from io import BytesIO
import json
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZIP_DEFLATED, ZipFile

from stage_android_jitpack_release import stage_release
from verify_android_aar import ABI_ELF, HOST_CLASSES, HOST_SUSPEND_METHODS, HOST_SYMBOLS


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
        interfaces = {}
        for owner, method in HOST_SUSPEND_METHODS:
            interfaces.setdefault(owner, []).append(f"    suspend fun `{method}`(): Unit")
        declarations = [f"fun {symbol}()" for symbol in sorted(HOST_SYMBOLS)]
        for owner, methods in interfaces.items():
            declarations.extend([f"public interface {owner}Interface {{", *methods, "}"])
        self.bindings.write_text("\n".join(declarations) + "\n")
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

    def runtime_apk(self, abis=tuple(ABI_ELF), altered_abi=None, dex=b"dex fixture"):
        """Write a compressed APK with the same SDK libraries as the release."""
        apk = self.root / "sdk-androidTest.apk"
        with ZipFile(self.aar) as release, ZipFile(apk, "w", ZIP_DEFLATED) as archive:
            archive.writestr("classes.dex", dex)
            for abi in abis:
                library = release.read(f"jni/{abi}/libmp_sdk_ffi.so")
                if abi == altered_abi:
                    library += b"stale native code"
                archive.writestr(f"lib/{abi}/libmp_sdk_ffi.so", library)
        return apk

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

    def test_staging_records_the_verified_apk_alongside_the_release(self):
        """Record which APK was scanned when all its SDK slices match."""
        apk = self.runtime_apk()
        stage_release(self.aar, self.pom, self.bindings, str(self.nm), "0.1.0", self.output, apk=apk)
        receipt = json.loads((self.output / "receipt.json").read_text())
        self.assertEqual(receipt["instrumentation_apk"]["sha256"], sha256(apk.read_bytes()).hexdigest())

    def test_staging_rejects_a_management_route_in_the_installable_apk(self):
        """Reject a route in a compressed APK member even when the AAR is clean."""
        apk = self.runtime_apk(dex=b"/api/v1/tenant")
        with self.assertRaisesRegex(ValueError, r"classes.dex.*?/api/v1/tenant"):
            stage_release(self.aar, self.pom, self.bindings, str(self.nm), "0.1.0", self.output, apk=apk)
        self.assertFalse(self.output.exists())

    def test_staging_rejects_an_apk_missing_one_release_abi(self):
        """A clean ARM-only APK cannot cover all three release slices."""
        apk = self.runtime_apk(abis=("arm64-v8a", "armeabi-v7a"))
        with self.assertRaisesRegex(ValueError, r"Expected JNI slices.*x86_64"):
            stage_release(self.aar, self.pom, self.bindings, str(self.nm), "0.1.0", self.output, apk=apk)
        self.assertFalse(self.output.exists())

    def test_staging_rejects_clean_but_different_apk_sdk_bytes(self):
        """A stale native SDK must not be accepted as evidence for the release."""
        apk = self.runtime_apk(altered_abi="x86_64")
        with self.assertRaisesRegex(ValueError, r"lib/x86_64/libmp_sdk_ffi.so differs"):
            stage_release(self.aar, self.pom, self.bindings, str(self.nm), "0.1.0", self.output, apk=apk)
        self.assertFalse(self.output.exists())


if __name__ == "__main__":
    unittest.main()
