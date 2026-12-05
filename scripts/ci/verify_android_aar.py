"""Verify the Android release AAR and its Maven publication metadata."""

import argparse
from io import BytesIO
from pathlib import Path
import re
import shutil
import struct
import subprocess
from tempfile import TemporaryDirectory
from xml.etree import ElementTree
from zipfile import ZipFile

from verify_sdk_versions import read_workspace_versions


REPO = Path(__file__).resolve().parents[2]
ANDROID = REPO / "sdk/platforms/android"
ABI_ELF = {"arm64-v8a": (2, 183), "armeabi-v7a": (1, 40), "x86_64": (2, 62)}
HOST_SYMBOLS = {
    "uniffi_mp_sdk_ffi_fn_method_mpsdkbuilder_build",
    "uniffi_mp_sdk_ffi_fn_method_mpsdk_bind_app",
    "uniffi_mp_sdk_ffi_fn_method_appsession_im",
    "uniffi_mp_sdk_ffi_fn_constructor_messagingclient_for_wire2",
    "uniffi_mp_sdk_ffi_fn_constructor_filemanager_open_local",
    "uniffi_mp_sdk_ffi_fn_method_appsession_request",
    "uniffi_mp_sdk_ffi_fn_method_requestclient_send",
    "uniffi_mp_sdk_ffi_fn_method_appsession_track",
    "uniffi_mp_sdk_ffi_fn_method_trackclient_track_batch",
    "uniffi_mp_sdk_ffi_fn_method_trackclient_flush",
    "uniffi_mp_sdk_ffi_fn_method_mpsdkbuilder_set_path_resolver",
    "uniffi_mp_sdk_ffi_fn_method_appsession_resolve_virtual_path",
    "uniffi_mp_sdk_ffi_fn_method_appsession_to_virtual_path",
    "uniffi_mp_sdk_ffi_fn_method_appsession_media",
    "uniffi_mp_sdk_ffi_fn_method_mediaclient_compress_image",
    "uniffi_mp_sdk_ffi_fn_method_mpsdkbuilder_set_media_processor",
    "uniffi_mp_sdk_ffi_fn_method_mediaclient_compress_video",
    "uniffi_mp_sdk_ffi_fn_method_mediaclient_video_task",
    "uniffi_mp_sdk_ffi_fn_method_mediaclient_cancel_video_task",
}
HOST_CLASSES = (
    "MpSdkBuilder",
    "MpSdk",
    "AppSession",
    "ImClient",
    "FileManager",
    "RequestClient",
    "TrackClient",
    "VirtualPathResolver",
    "MediaClient",
    "KeystoreSecureStorage",
)
HOST_SUSPEND_METHODS = (
    ("MpSdkBuilder", "build"),
    ("MpSdk", "bindApp"),
    ("RequestClient", "send"),
    ("TrackClient", "trackBatch"),
    ("TrackClient", "flush"),
    ("AppSession", "resolveVirtualPath"),
    ("AppSession", "toVirtualPath"),
    ("MediaClient", "compressImage"),
    ("MediaClient", "compressVideo"),
    ("MediaClient", "transcodeVideo"),
)
LEGACY_CLASSES = ("SdkClient", "SdkConfig", "AuthManager", "AuthEventListener", "FileClient")
LEGACY_SYMBOLS = {
    "mp_sdk_ffi_create_client",
    "uniffi_mp_sdk_ffi_fn_func_create_client",
    "uniffi_mp_sdk_ffi_fn_free_sdkclient",
    "uniffi_mp_sdk_ffi_fn_constructor_messagingclient_create",
    "uniffi_mp_sdk_ffi_fn_constructor_messagingclient_newwithstorageconfig",
    "uniffi_mp_sdk_ffi_fn_free_authmanager",
    "uniffi_mp_sdk_ffi_fn_free_fileclient",
    "uniffi_mp_sdk_ffi_fn_constructor_filemanager_create",
}


def verify_jni_entries(archive, expected_abis, prefix="jni"):
    """Return the SDK JNI paths after checking the archive has the requested slices."""
    expected = {abi: f"{prefix}/{abi}/libmp_sdk_ffi.so" for abi in expected_abis}
    libraries = [
        name for name in archive.namelist()
        if name.startswith(f"{prefix}/") and name.endswith(".so")
    ]
    entries = [name for name in libraries if name.endswith("/libmp_sdk_ffi.so")]
    if sorted(entries) != sorted(expected.values()):
        raise ValueError(f"Expected JNI slices {', '.join(expected)}. Found {', '.join(entries)}")
    unexpected_abis = {name.split("/")[1] for name in libraries} - expected.keys()
    if unexpected_abis:
        raise ValueError(f"Unexpected JNI ABI directories: {sorted(unexpected_abis)}")
    return expected


def verify_elf_header(header, abi):
    """Check that the library is a little-endian shared ELF for its declared ABI."""
    elf_class, machine = ABI_ELF[abi]
    ident = b"\x7fELF" + bytes((elf_class, 1))
    if (
        len(header) < 20
        or not header.startswith(ident)
        or struct.unpack_from("<HH", header, 16) != (3, machine)
    ):
        raise ValueError(f"Invalid shared ELF for {abi}")


def verify_pom(pom, sdk_version):
    """Check the Maven coordinates and AAR packaging against the SDK version."""
    root = ElementTree.parse(pom).getroot()
    namespace = "{http://maven.apache.org/POM/4.0.0}"
    fields = ("groupId", "artifactId", "version", "packaging")
    values = tuple(root.findtext(namespace + field) for field in fields)
    if values != ("co.mp", "mp-sdk", sdk_version, "aar"):
        raise ValueError(f"Expected co.mp:mp-sdk:{sdk_version} (aar). Found {values}")


def read_sdk_version():
    """Derive the release version from Cargo and check both native crates agree."""
    versions = read_workspace_versions(REPO)
    version = versions["mp-sdk-core"]
    if versions["mp-sdk-ffi"] != version:
        raise ValueError("mp-sdk-core and mp-sdk-ffi release versions differ")
    return version


def verify_aar(aar, expected_abis, bindings, llvm_nm):
    """Verify packaged classes and each slice's exports against the generated Kotlin."""
    source = bindings.read_text(encoding="utf-8")
    symbols = set(re.findall(r"\bfun ((?:uniffi|ffi)_mp_sdk_ffi_\w+)\(", source))
    if not HOST_SYMBOLS <= symbols:
        raise ValueError(f"Generated Kotlin lacks host signatures: {sorted(HOST_SYMBOLS - symbols)}")
    for owner, method in HOST_SUSPEND_METHODS:
        interface_pattern = rf"^public interface {owner}Interface\s*\{{(.*?)^\}}"
        suspend_pattern = rf"^\s*suspend +fun +(?:`{method}`|{method})\s*\("
        interface = re.search(interface_pattern, source, re.MULTILINE | re.DOTALL)
        if not interface or not re.search(suspend_pattern, interface[1], re.MULTILINE):
            raise ValueError(f"Generated Kotlin {owner}.{method} must be suspend")

    with ZipFile(aar) as archive:
        entries = verify_jni_entries(archive, expected_abis)
        with ZipFile(BytesIO(archive.read("classes.jar"))) as classes:
            paths = set(classes.namelist())
            missing = {f"co/mp/sdk/{name}.class" for name in HOST_CLASSES} - paths
            if missing:
                raise ValueError(f"Packaged Kotlin classes are missing: {sorted(missing)}")
            legacy = {f"co/mp/sdk/{name}.class" for name in LEGACY_CLASSES} & paths
            if legacy:
                raise ValueError(f"Platform AAR exposes legacy client classes: {sorted(legacy)}")

        with TemporaryDirectory(prefix="mp-android-aar-") as directory:
            library = Path(directory) / "libmp_sdk_ffi.so"
            for abi, entry in entries.items():
                with archive.open(entry) as source, library.open("wb") as target:
                    header = source.read(20)
                    verify_elf_header(header, abi)
                    target.write(header)
                    shutil.copyfileobj(source, target)
                exported = set(subprocess.check_output(
                    [llvm_nm, "--dynamic", "--defined-only", "--format=just-symbols", library],
                    text=True,
                ).splitlines())
                missing_symbols = symbols - exported
                if missing_symbols:
                    raise ValueError(f"{abi} lacks Kotlin JNI exports: {sorted(missing_symbols)}")
                legacy_symbols = LEGACY_SYMBOLS & exported
                if legacy_symbols:
                    raise ValueError(f"{abi} exposes legacy client symbols: {sorted(legacy_symbols)}")
                print(f"{abi}: {len(symbols)} UniFFI exports verified")


def main():
    """Run the release checks, using all three supported ABIs by default."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--aar", type=Path, default=ANDROID / "build/outputs/aar/mp-sdk-android-release.aar")
    parser.add_argument("--pom", type=Path, default=ANDROID / "build/publications/release/pom-default.xml")
    parser.add_argument("--llvm-nm", default="llvm-nm")
    parser.add_argument("--abi", action="append", choices=ABI_ELF, help="Override the release ABI set for local checks")
    args = parser.parse_args()
    version = read_sdk_version()
    verify_pom(args.pom, version)
    bindings = ANDROID / "src/main/kotlin/co/mp/sdk/mp_sdk_ffi.kt"
    verify_aar(args.aar, args.abi or tuple(ABI_ELF), bindings, args.llvm_nm)
    print(f"Verified Android AAR co.mp:mp-sdk:{version}")


if __name__ == "__main__":
    main()
