"""Regression tests for the native SDK management surface gate."""

from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
import plistlib
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
from zipfile import ZIP_DEFLATED, ZipFile

from verify_native_sdk_surface import (
    BLOCK_SIZE,
    dart_platform_exports,
    main,
    verify_artifact,
    verify_dart_platform,
)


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

    def test_dart_platform_gate_rejects_a_legacy_export_with_the_sdk_prefix(self):
        """A legacy constructor cannot enter the shared platform binary."""
        with TemporaryDirectory() as directory:
            library = Path(directory) / "libmp_sdk_dart_platform.so"
            library.write_bytes(b"binary fixture")
            symbols = "mp_sdk_ffi_dart_create T 100 40\nmp_sdk_ffi_create_client T 140 40\n"
            error = StringIO()
            with (
                patch.object(sys, "argv", ["verify_native_sdk_surface.py", "--dart-platform", str(library)]),
                patch("subprocess.check_output", return_value=symbols),
                redirect_stdout(StringIO()),
                redirect_stderr(error),
                self.assertRaises(SystemExit) as failure,
            ):
                main()
            self.assertEqual(failure.exception.code, 1, error.getvalue())
            self.assertIn("unexpected Dart platform export: mp_sdk_ffi_create_client", error.getvalue())

    def test_dart_platform_gate_requires_the_transport_and_shared_abi(self):
        """Mach-O labels use an underscore and the Dart free function must be present."""
        library = Path("libmp_sdk_dart_platform.dylib")
        expected = dart_platform_exports()
        self.assertIn("mp_sdk_ffi_free_string", expected)
        symbols = "\n".join(f"_{name}" for name in expected)
        with patch("subprocess.check_output", return_value=symbols) as nm:
            verify_dart_platform(library)
        nm.assert_called_once_with(["nm", "-gUj", str(library)], text=True)
        missing = "\n".join(f"_{name}" for name in expected - {"mp_sdk_ffi_dart_free"})
        with patch("subprocess.check_output", return_value=missing):
            with self.assertRaisesRegex(ValueError, "missing Dart platform export: mp_sdk_ffi_dart_free"):
                verify_dart_platform(library)
