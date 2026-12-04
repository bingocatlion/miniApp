"""Exercise the filesystem and manifest contracts of SwiftPM release staging."""

from hashlib import sha256
import json
from pathlib import Path
import plistlib
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZipFile

from stage_swiftpm_release import stage_release


class SwiftPmReleaseTest(unittest.TestCase):
    """Use a small versioned xcframework to inspect the staged release."""

    def setUp(self):
        """Copy the real manifest shape and provide three lightweight test slices."""
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.package = self.root / "ios"
        self.framework = self.package / "MpSdk.xcframework"
        self.framework.mkdir(parents=True)
        self.output = self.root / "release"
        self.artifact_url = "https://sdk.example.test/releases/0.2.0/MpSdk.xcframework.zip"
        tracked = Path(__file__).resolve().parents[2] / "sdk/platforms/ios/Package.swift"
        (self.package / "Package.swift").write_bytes(tracked.read_bytes())
        (self.package / "Sources/MpSdk").mkdir(parents=True)
        (self.package / "Sources/MpSdk/Probe.swift").write_text("public let probe = true\n")
        self.header = self.package / "Sources/MpSdk/MpSdkFFI.h"
        self.header.write_text("int sdk_version_probe(void);\n")
        (self.package / "Tests/MpSdkTests").mkdir(parents=True)
        (self.package / "Tests/MpSdkTests/ProbeTests.swift").write_text("import XCTest\n")
        self.slices = ["ios-arm64", "ios-arm64_x86_64-simulator", "macos-arm64"]
        for identifier in self.slices:
            folder = self.framework / identifier
            folder.mkdir()
            (folder / "libmp_sdk_ffi.a").write_bytes(f"sample archive for {identifier}".encode())
            (folder / "Headers").mkdir()
            (folder / "Headers/MpSdkFFI.h").write_bytes(self.header.read_bytes())
        self.write_plist(self.slices)

    def write_plist(self, slices):
        """Declare the available library paths used by Apple's package format."""
        self.framework.joinpath("Info.plist").write_bytes(
            plistlib.dumps({"AvailableLibraries": [
                {"LibraryIdentifier": identifier, "LibraryPath": "libmp_sdk_ffi.a", "HeadersPath": "Headers"}
                for identifier in slices
            ]})
        )

    def test_stages_manifest_with_the_exact_archive_checksum_and_version(self):
        """Deliver a package checkout and a binary attachment with a matching checksum."""
        stage_release(self.package, self.framework, self.artifact_url, "0.2.0", self.output)
        archive = self.output / "artifacts/MpSdk.xcframework.zip"
        self.assertTrue(archive.is_file(), "SwiftPM release attachment missing")
        digest = sha256(archive.read_bytes()).hexdigest()
        with ZipFile(archive) as binary:
            for identifier in self.slices:
                self.assertIn(f"MpSdk.xcframework/{identifier}/libmp_sdk_ffi.a", binary.namelist())
        manifest = self.output / "package/Package.swift"
        self.assertIn(f'url: "{self.artifact_url}"', manifest.read_text())
        self.assertIn(f'checksum: "{digest}"', manifest.read_text())
        self.assertTrue((self.output / "package/Sources/MpSdk/Probe.swift").is_file())
        receipt = json.loads((self.output / "receipt.json").read_text())
        self.assertEqual(receipt["tag"], "0.2.0")
        self.assertEqual(receipt["sha256"], digest)

    def test_rejects_a_stale_binary_header_without_staging_a_partial_release(self):
        """Keep the published package and its binary tied to the same generated ABI."""
        old_header = self.framework / "macos-arm64/Headers/MpSdkFFI.h"
        old_header.write_text("int old_sdk_version_probe(void);\n")
        with self.assertRaisesRegex(ValueError, r"macos-arm64.*MpSdkFFI\.h"):
            stage_release(self.package, self.framework, self.artifact_url, "0.2.0", self.output)
        self.assertFalse(self.output.exists())

    def test_rejects_an_incomplete_release(self):
        """Require both iOS variants and the macOS library before producing a ZIP."""
        self.write_plist(self.slices[:-1])
        with self.assertRaisesRegex(ValueError, "Expected SwiftPM release slices"):
            stage_release(self.package, self.framework, self.artifact_url, "0.2.0", self.output)
        self.assertFalse(self.output.exists())

    def test_preserves_an_existing_release_directory(self):
        """Refuse to replace an existing published or staged release directory."""
        self.output.mkdir()
        receipt = self.output / "receipt.json"
        receipt.write_text("existing release")
        with self.assertRaisesRegex(FileExistsError, "release directory already exists"):
            stage_release(self.package, self.framework, self.artifact_url, "0.2.0", self.output)
        self.assertEqual(receipt.read_text(), "existing release")
