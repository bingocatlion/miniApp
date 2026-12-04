"""Stage a versioned SwiftPM release from an already built MpSdk xcframework."""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
from tempfile import TemporaryDirectory
from urllib.parse import urlsplit

from verify_native_sdk_surface import verify_xcframework
from verify_sdk_versions import REPO, read_workspace_versions, verify_sdk_versions


XCFRAMEWORK_NAME = "MpSdk.xcframework"
RELEASE_SLICES = {"ios-arm64", "ios-arm64_x86_64-simulator", "macos-arm64"}
LOCAL_TARGET_PATH = re.compile(r'^([ \t]*)path: "MpSdk\.xcframework"[ \t]*$', re.MULTILINE)


def archive_checksum(archive):
    """Hash the exact bytes consumers will download without loading the ZIP into memory."""
    digest = sha256()
    with archive.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def remote_manifest(template, artifact_url, checksum):
    """Use the tracked package as the source of platforms, products and linker settings."""
    rendered, substitutions = LOCAL_TARGET_PATH.subn(
        lambda match: f'{match[1]}url: {json.dumps(artifact_url, ensure_ascii=False)},\n'
                      f'{match[1]}checksum: "{checksum}"',
        template,
    )
    if substitutions != 1:
        raise ValueError("Package.swift must contain exactly one local MpSdk xcframework target")
    return rendered


def stage_release(package_source, xcframework, artifact_url, version, output):
    """Write the release repository and its binary archive into a new directory."""
    url = urlsplit(artifact_url)
    if url.scheme != "https" or not url.hostname or not url.path.endswith(".zip"):
        raise ValueError("SwiftPM requires an HTTPS URL for the xcframework ZIP")
    if output.exists() or output.is_symlink():
        raise FileExistsError(f"SwiftPM release directory already exists: {output}")
    if xcframework.name != XCFRAMEWORK_NAME:
        raise ValueError(f"Expected an xcframework named {XCFRAMEWORK_NAME}")
    with (xcframework / "Info.plist").open("rb") as manifest:
        items = plistlib.load(manifest).get("AvailableLibraries", [])
    slices = [item["LibraryIdentifier"] for item in items]
    if len(slices) != len(RELEASE_SLICES) or set(slices) != RELEASE_SLICES:
        raise ValueError(f"Expected SwiftPM release slices {sorted(RELEASE_SLICES)}, found {slices}")
    header = (package_source / "Sources/MpSdk/MpSdkFFI.h").read_bytes()
    framework_root = xcframework.resolve()
    for item in items:
        identifier = item["LibraryIdentifier"]
        binary_header = xcframework / identifier / item["HeadersPath"] / "MpSdkFFI.h"
        if not binary_header.resolve().is_relative_to(framework_root) or binary_header.read_bytes() != header:
            raise ValueError(f"{identifier}: MpSdkFFI.h differs from the Swift package header; rebuild with --sync-swift")
    verify_xcframework(xcframework)

    template = (package_source / "Package.swift").read_text(encoding="utf-8")
    output.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix=".swiftpm-stage-", dir=output.parent) as directory:
        staged = Path(directory) / "release"
        package = staged / "package"
        artifacts = staged / "artifacts"
        artifacts.mkdir(parents=True)
        archive = Path(shutil.make_archive(
            str(artifacts / XCFRAMEWORK_NAME), "zip", root_dir=xcframework.parent, base_dir=xcframework.name
        ))
        checksum = archive_checksum(archive)
        shutil.copytree(package_source / "Sources/MpSdk", package / "Sources/MpSdk")
        shutil.copytree(package_source / "Tests/MpSdkTests", package / "Tests/MpSdkTests")
        (package / "Package.swift").write_text(remote_manifest(template, artifact_url, checksum), encoding="utf-8")
        receipt = {
            "product": "MpSdk",
            "version": version,
            "tag": version,
            "artifact": f"artifacts/{archive.name}",
            "artifact_url": artifact_url,
            "sha256": checksum,
            "slices": sorted(slices),
        }
        (staged / "receipt.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
        staged.rename(output)


def main():
    """Verify the SDK source version and stage a release without publishing it."""
    parser = argparse.ArgumentParser(description=__doc__)
    package_source = REPO / "sdk/platforms/ios"
    parser.add_argument("--xcframework", type=Path, default=package_source / XCFRAMEWORK_NAME)
    parser.add_argument("--artifact-url", required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        version = verify_sdk_versions(REPO, read_workspace_versions(REPO))
        stage_release(package_source, args.xcframework, args.artifact_url, version, args.output)
    except (KeyError, OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"SwiftPM staging failed: {error}\n")
    print(f"Staged SwiftPM MpSdk {version} in {args.output}")


if __name__ == "__main__":
    main()
