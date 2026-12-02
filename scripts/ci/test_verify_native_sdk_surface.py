"""Regression tests for the native SDK management surface gate."""

from pathlib import Path
import plistlib
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZIP_DEFLATED, ZipFile

from verify_native_sdk_surface import BLOCK_SIZE, verify_artifact


class NativeSurfaceTest(unittest.TestCase):
    """Verify paths in packaged payloads, including compressed Android members."""

    def test_rejects_management_route_in_compressed_apk_library(self):
        """Scan the SDK library inside the APK, where a raw scan misses the route."""
        prefix = b"/api/v1/admin"
        route = prefix + b"/apps"
        entry = "lib/arm64-v8a/libmp_sdk_ffi.so"
        with TemporaryDirectory() as directory:
            artifact = Path(directory) / "demo.apk"
            with ZipFile(artifact, "w", ZIP_DEFLATED) as package:
                package.writestr(entry, b"\x7fELF\x00" + route)
            self.assertNotIn(route, artifact.read_bytes())
            with self.assertRaisesRegex(ValueError, rf"{entry}.*{prefix.decode()}"):
                verify_artifact(artifact)

    def test_rejects_management_prefix_across_read_boundary(self):
        """Keep enough trailing bytes to detect a split prefix in a Dart library."""
        with TemporaryDirectory() as directory:
            library = Path(directory) / "libmp_sdk_ffi.dylib"
            library.write_bytes(b"\x00" * (BLOCK_SIZE - 6) + b"/api/v1/tenant")
            with self.assertRaisesRegex(ValueError, "/api/v1/tenant"):
                verify_artifact(library)

    def test_scans_every_declared_xcframework_library(self):
        """Check both the device and simulator slice, not just the first one."""
        with TemporaryDirectory() as directory:
            bundle = Path(directory) / "MpSdk.xcframework"
            slices = ("ios-arm64", "ios-arm64_x86_64-simulator")
            entries = []
            for name in slices:
                library = bundle / name / "libmp_sdk_ffi.a"
                library.parent.mkdir(parents=True)
                library.write_bytes(b"/v1/dist/manifest\x00/oauth2/token")
                entries.append({"LibraryIdentifier": name, "LibraryPath": library.name})
            with (bundle / "Info.plist").open("wb") as manifest:
                plistlib.dump({"AvailableLibraries": entries}, manifest)
            verify_artifact(bundle)
            library.write_bytes(b"/api/v1/dev")
            with self.assertRaisesRegex(ValueError, f"{slices[1]}.*?/api/v1/dev"):
                verify_artifact(bundle)

    def test_rejects_android_archive_without_sdk(self):
        """A misplaced APK or AAR must not satisfy the packaging gate."""
        with TemporaryDirectory() as directory:
            artifact = Path(directory) / "empty.aar"
            with ZipFile(artifact, "w") as package:
                package.writestr("AndroidManifest.xml", b"manifest")
            with self.assertRaisesRegex(ValueError, "has no packaged libmp_sdk_ffi.so"):
                verify_artifact(artifact)
