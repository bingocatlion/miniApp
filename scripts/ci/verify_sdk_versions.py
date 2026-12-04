"""Check host SDK package versions against the Rust core."""

import argparse
import json
from pathlib import Path
import re
import subprocess


REPO = Path(__file__).resolve().parents[2]
RUST_BINDINGS = ("mp-sdk-ffi", "mp-sdk-wasm", "mp-sdk-c-abi-core", "mp-sdk-dart-platform")
DART_VERSION = (
    r"""^version:[ \t]*(?P<quote>["']?)(?P<version>[^"' \t\r\n#]+)(?P=quote)[ \t]*(?:#[^\r\n]*)?$"""
)
VERSION_DECLARATIONS = {
    "sdk/platforms/android/gradle.properties": r"^VERSION_NAME[ \t]*=[ \t]*(?P<version>\S+)[ \t]*$",
    "sdk/platforms/android/build.gradle.kts": (
        r'^[ \t]*artifactId\s*=\s*"mp-sdk"\s+version\s*=\s*"(?P<version>[^"\r\n]+)"'
    ),
    "sdk/bindings-dart/pubspec.yaml": DART_VERSION,
    "sdk/platforms/flutter/pubspec.yaml": DART_VERSION,
    "sdk/bindings-dart/android/src/main/kotlin/co/mp/sdk/MpSdkPlugin.kt": (
        r'^[ \t]*private const val SDK_VERSION\s*=\s*"(?P<version>[^"\r\n]+)"'
    ),
    "sdk/scripts/build-config.sh": r'^export MP_SDK_VERSION="(?P<version>[^"\r\n]+)"',
}


def read_workspace_versions(root):
    """Read workspace versions from Cargo without resolving or building dependencies."""
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
        cwd=root,
        text=True,
    )
    return {item["name"]: item["version"] for item in json.loads(metadata)["packages"]}


def verify_version(source, expected, actual):
    """Fail with the version source and both values if a declaration has drifted."""
    if actual != expected:
        raise ValueError(f"{source}: expected {expected}, found {actual}")


def verify_sdk_versions(root, versions):
    """Return the aligned host SDK version."""
    version = versions.get("mp-sdk-core")
    if not version or not version.startswith("0."):
        raise ValueError(f"mp-sdk-core: expected a 0.x prerelease version, found {version}")
    for binding in RUST_BINDINGS:
        verify_version(binding, version, versions.get(binding))
    for manifest in ("sdk/platforms/web/package.json", "sdk/bindings-wasm/package.json"):
        package = json.loads((root / manifest).read_text(encoding="utf-8"))
        verify_version(manifest, version, package.get("version"))
    for source, pattern in VERSION_DECLARATIONS.items():
        declarations = list(re.finditer(pattern, (root / source).read_text(encoding="utf-8"), re.MULTILINE))
        if len(declarations) != 1:
            raise ValueError(f"{source}: expected one SDK version declaration, found {len(declarations)}")
        verify_version(source, version, declarations[0]["version"])
    return version


def main():
    """Run the version preflight for the current checkout."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.parse_args()
    try:
        version = verify_sdk_versions(REPO, read_workspace_versions(REPO))
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"SDK version check failed: {error}\n")
    print(f"Verified host SDK source versions against mp-sdk-core {version}")


if __name__ == "__main__":
    main()
