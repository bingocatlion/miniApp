"""Verify native SDK endpoint isolation and the shared Dart platform exports."""

import argparse
from pathlib import Path
import plistlib
import re
import subprocess
from zipfile import BadZipFile, ZipFile

BLOCK_SIZE = 1024 * 1024
PREFIX_LENGTH = len(b"/api/v1/tenant")
MANAGEMENT_PATH = re.compile(rb"/api/v1/(?:admin|tenant|dev)")
SHARED_HEADER = Path(__file__).resolve().parents[2] / "sdk/bindings-harmony/include/mp_sdk.h"
DART_TRANSPORT = {
    "mp_sdk_ffi_dart_create",
    "mp_sdk_ffi_dart_free",
    "mp_sdk_ffi_dart_invoke",
    "mp_sdk_ffi_dart_port_complete",
    "mp_sdk_ffi_dart_port_request",
}


def scan_payload(payload, name):
    """Reject a management route, including one that spans two reads."""
    tail = b""
    while block := payload.read(BLOCK_SIZE):
        data = tail + block
        if hit := MANAGEMENT_PATH.search(data):
            raise ValueError(f"{name} contains management path {hit.group().decode('ascii')}")
        tail = data[-(PREFIX_LENGTH - 1):]


def verify_android_package(artifact):
    """Scan decompressed APK or AAR members and require a native SDK library."""
    sdk_prefix = "lib/" if artifact.suffix == ".apk" else "jni/"
    with ZipFile(artifact) as package:
        members = package.infolist()
        if not any(
            member.filename.startswith(sdk_prefix)
            and member.filename.endswith("/libmp_sdk_ffi.so")
            for member in members
        ):
            raise ValueError(f"{artifact} has no packaged libmp_sdk_ffi.so")
        for member in members:
            if not member.is_dir():
                with package.open(member) as payload:
                    scan_payload(payload, f"{artifact}!{member.filename}")


def verify_xcframework(artifact):
    """Scan each library declared by the xcframework, including universal slices."""
    with (artifact / "Info.plist").open("rb") as manifest:
        libraries = plistlib.load(manifest).get("AvailableLibraries", [])
    if not libraries:
        raise ValueError(f"{artifact} has no declared native libraries")
    root = artifact.resolve()
    for item in libraries:
        library = artifact / item["LibraryIdentifier"] / item["LibraryPath"]
        if library.suffix == ".framework":
            library /= library.stem
        if not library.resolve().is_relative_to(root):
            raise ValueError(f"{artifact} declares a library outside the bundle")
        with library.open("rb") as payload:
            scan_payload(payload, library)


def verify_artifact(artifact):
    """Scan a packaged SDK or native library for management endpoint paths."""
    if artifact.suffix in {".apk", ".aar"}:
        verify_android_package(artifact)
    elif artifact.suffix == ".xcframework":
        verify_xcframework(artifact)
    elif artifact.suffix in {".a", ".dylib", ".so", ".dll"}:
        with artifact.open("rb") as payload:
            scan_payload(payload, artifact)
    else:
        raise ValueError(f"Unsupported SDK artifact: {artifact}")


def dart_platform_exports():
    """Read the shared C ABI and add the five Dart listener transport functions."""
    header = SHARED_HEADER.read_text(encoding="utf-8")
    shared = set(re.findall(r"\b(mp_sdk_ffi_\w+)\s*\(", header))
    if not shared:
        raise ValueError(f"{SHARED_HEADER} has no shared SDK declarations")
    return shared | DART_TRANSPORT


def verify_dart_platform(artifact):
    """Require the shared SDK C ABI and reject all other defined dynamic exports."""
    if artifact.suffix == ".dylib":
        args = ["nm", "-gUj"]
    elif artifact.suffix == ".so":
        args = ["nm", "-D", "--defined-only", "--format=posix"]
    else:
        raise ValueError(f"Unsupported Dart platform library: {artifact}")
    result = subprocess.check_output([*args, str(artifact)], text=True)
    names = {line.split()[0] for line in result.splitlines() if line.strip()}
    if artifact.suffix == ".dylib":
        names = {name.removeprefix("_") for name in names}
    expected = dart_platform_exports()
    if names - expected:
        raise ValueError(f"unexpected Dart platform export: {', '.join(sorted(names - expected))}")
    if expected - names:
        raise ValueError(f"missing Dart platform export: {', '.join(sorted(expected - names))}")


def main():
    """Check release artifacts passed by a caller or CI packaging job."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dart-platform", action="store_true", help="verify the shared Dart platform ABI exports")
    parser.add_argument("artifacts", type=Path, nargs="+")
    args = parser.parse_args()
    for artifact in args.artifacts:
        try:
            verify_artifact(artifact)
            if args.dart_platform:
                verify_dart_platform(artifact)
        except (BadZipFile, KeyError, OSError, ValueError, subprocess.CalledProcessError) as error:
            parser.exit(1, f"native SDK surface: {error}\n")
        print(f"{artifact}: no management paths")
        if args.dart_platform:
            print(f"{artifact}: shared Dart platform exports verified")


if __name__ == "__main__":
    main()
