"""Stage a verified three-ABI Android SDK as a tagged JitPack checkout."""

import argparse
import json
from pathlib import Path
from shutil import copyfile
import subprocess
from tempfile import TemporaryDirectory
from xml.etree import ElementTree
from zipfile import BadZipFile

from android_jitpack_install import FILES, RELEASE_TAG, file_checksum
from verify_android_aar import ABI_ELF, ANDROID, verify_aar, verify_pom
from verify_native_sdk_surface import verify_android_package
from verify_sdk_versions import REPO, read_workspace_versions, verify_sdk_versions


JITPACK_CONFIG = 'jdk:\n  - openjdk17\ninstall:\n  - python3 install.py "$VERSION"\n'


def stage_release(aar, pom, bindings, llvm_nm, version, output):
    """Write the verified publication and its install hook into a new checkout."""
    if not RELEASE_TAG.fullmatch(version):
        raise ValueError(f"Expected an Android SDK prerelease tag, found {version}")
    if output.exists() or output.is_symlink():
        raise FileExistsError(f"Android JitPack directory already exists: {output}")
    output.parent.mkdir(parents=True, exist_ok=True)
    with TemporaryDirectory(prefix=".jitpack-stage-", dir=output.parent) as directory:
        checkout = Path(directory) / "release"
        checkout.mkdir()
        staged_aar = checkout / "mp-sdk.aar"
        staged_pom = checkout / "pom.xml"
        copyfile(aar, staged_aar)
        # A POM-only release should not advertise Gradle module metadata. The XML
        # round trip drops that marker comment and preserves Maven dependencies.
        ElementTree.register_namespace("", "http://maven.apache.org/POM/4.0.0")
        ElementTree.register_namespace("xsi", "http://www.w3.org/2001/XMLSchema-instance")
        ElementTree.parse(pom).write(staged_pom, encoding="utf-8", xml_declaration=True)
        verify_pom(staged_pom, version)
        verify_aar(staged_aar, tuple(ABI_ELF), bindings, llvm_nm)
        verify_android_package(staged_aar)

        receipt = {
            "version": version,
            "coordinates": f"co.mp:mp-sdk:{version}",
            "abis": list(ABI_ELF),
            "sha256": {name: file_checksum(checkout / name) for name in FILES},
        }
        (checkout / "receipt.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
        (checkout / "jitpack.yml").write_text(JITPACK_CONFIG, encoding="utf-8")
        copyfile(Path(__file__).with_name("android_jitpack_install.py"), checkout / "install.py")
        checkout.rename(output)


def main():
    """Stage only the release candidate matching the SDK source preflight."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--aar", type=Path, default=ANDROID / "build/outputs/aar/mp-sdk-android-release.aar")
    parser.add_argument("--pom", type=Path, default=ANDROID / "build/publications/release/pom-default.xml")
    parser.add_argument("--llvm-nm", required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        version = verify_sdk_versions(REPO, read_workspace_versions(REPO))
        bindings = ANDROID / "src/main/kotlin/co/mp/sdk/mp_sdk_ffi.kt"
        stage_release(args.aar, args.pom, bindings, args.llvm_nm, version, args.output)
    except (BadZipFile, ElementTree.ParseError, OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Android JitPack staging failed: {error}\n")
    print(f"Staged Android JitPack release {version} in {args.output}")


if __name__ == "__main__":
    main()
