"""Regression tests for the Android release AAR checks."""

from io import BytesIO
from pathlib import Path
import struct
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZipFile

from verify_android_aar import HOST_CLASSES, HOST_SYMBOLS, verify_aar, verify_elf_header, verify_jni_entries, verify_pom


class AndroidAarChecks(unittest.TestCase):
    """Exercise the failure paths that can admit a mispackaged AAR."""

    def test_release_rejects_an_arm64_only_archive(self):
        buffer = BytesIO()
        with ZipFile(buffer, "w") as archive:
            archive.writestr("jni/arm64-v8a/libmp_sdk_ffi.so", b"")
        with ZipFile(buffer) as archive:
            with self.assertRaisesRegex(ValueError, "armeabi-v7a.*x86_64"):
                verify_jni_entries(archive, ("arm64-v8a", "armeabi-v7a", "x86_64"))

    def test_rejects_a_mislabeled_shared_object(self):
        arm64_header = b"\x7fELF\x02\x01" + bytes(10) + struct.pack("<HH", 3, 183)
        verify_elf_header(arm64_header, "arm64-v8a")
        with self.assertRaisesRegex(ValueError, "x86_64"):
            verify_elf_header(arm64_header, "x86_64")

    def test_rejects_a_stale_library_from_an_unrequested_abi(self):
        buffer = BytesIO()
        with ZipFile(buffer, "w") as archive:
            archive.writestr("jni/arm64-v8a/libmp_sdk_ffi.so", b"")
            archive.writestr("jni/x86/libc++_shared.so", b"")
        with ZipFile(buffer) as archive:
            with self.assertRaisesRegex(ValueError, "Unexpected JNI ABI.*x86"):
                verify_jni_entries(archive, ("arm64-v8a",))

    def test_release_rejects_legacy_native_exports_even_when_host_symbols_match(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            classes = BytesIO()
            with ZipFile(classes, "w") as jar:
                for name in HOST_CLASSES:
                    jar.writestr(f"co/mp/sdk/{name}.class", b"")
            aar = root / "sdk.aar"
            with ZipFile(aar, "w") as archive:
                header = b"\x7fELF\x02\x01" + bytes(10) + struct.pack("<HH", 3, 183)
                archive.writestr("jni/arm64-v8a/libmp_sdk_ffi.so", header)
                archive.writestr("classes.jar", classes.getvalue())
            bindings = root / "MpSdk.kt"
            bindings.write_text("\n".join(f"fun {symbol}()" for symbol in HOST_SYMBOLS))
            nm = root / "llvm-nm"
            nm.write_text("#!/bin/sh\nprintf '%s\\n' " + " ".join(sorted(HOST_SYMBOLS)) + " mp_sdk_ffi_create_client\n")
            nm.chmod(0o755)
            with self.assertRaisesRegex(ValueError, "legacy client symbols"):
                verify_aar(aar, ("arm64-v8a",), bindings, str(nm))

    def test_rejects_maven_version_drift(self):
        with TemporaryDirectory() as directory:
            pom = Path(directory) / "pom.xml"
            pom.write_text(
                '<project xmlns="http://maven.apache.org/POM/4.0.0">'
                "<groupId>co.mp</groupId><artifactId>mp-sdk</artifactId>"
                "<version>0.1.0</version><packaging>aar</packaging></project>"
            )
            verify_pom(pom, "0.1.0")
            with self.assertRaisesRegex(ValueError, "co.mp:mp-sdk:0.2.0"):
                verify_pom(pom, "0.2.0")


if __name__ == "__main__":
    unittest.main()
