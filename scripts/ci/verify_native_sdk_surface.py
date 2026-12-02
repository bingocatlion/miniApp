"""Verify that packaged native SDKs contain no management endpoints."""

import argparse
from pathlib import Path
import plistlib
import re
from zipfile import BadZipFile, ZipFile

BLOCK_SIZE = 1024 * 1024
PREFIX_LENGTH = len(b"/api/v1/tenant")
MANAGEMENT_PATH = re.compile(rb"/api/v1/(?:admin|tenant|dev)")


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


def main():
    """Check release artifacts passed by a caller or CI packaging job."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("artifacts", type=Path, nargs="+")
    for artifact in parser.parse_args().artifacts:
        try:
            verify_artifact(artifact)
        except (BadZipFile, KeyError, OSError, ValueError) as error:
            parser.exit(1, f"native SDK surface: {error}\n")
        print(f"{artifact}: no management paths")


if __name__ == "__main__":
    main()
