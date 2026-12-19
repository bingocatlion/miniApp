"""Stage a verified three-ABI Android SDK as a tagged JitPack checkout."""

import argparse
from itertools import zip_longest
import json
from pathlib import Path
from shutil import copyfile
import subprocess
from tempfile import TemporaryDirectory
from xml.etree import ElementTree
from zipfile import BadZipFile, ZipFile

from android_jitpack_install import FILES, RELEASE_TAG, file_checksum
from verify_android_aar import ABI_ELF, ANDROID, verify_aar, verify_jni_entries, verify_pom
from verify_native_sdk_surface import BLOCK_SIZE, verify_android_package
from verify_sdk_versions import REPO, read_workspace_versions, verify_sdk_versions


JITPACK_CONFIG = 'jdk:\n  - openjdk17\ninstall:\n  - python3 install.py "$VERSION"\n'


def verify_runtime_apk(aar, apk):
    """Scan the installable APK and compare each SDK slice to the release AAR."""
    verify_android_package(apk)
    with ZipFile(aar) as release, ZipFile(apk) as installed:
        release_libraries = verify_jni_entries(release, ABI_ELF)
        installed_libraries = verify_jni_entries(installed, ABI_ELF, prefix="lib")
        for abi, path in installed_libraries.items():
            with release.open(release_libraries[abi]) as expected, installed.open(path) as actual:
                chunks = zip_longest(
                    iter(lambda: expected.read(BLOCK_SIZE), b""),
                    iter(lambda: actual.read(BLOCK_SIZE), b""),
                )
                if any(left != right for left, right in chunks):
                    raise ValueError(f"{apk}!{path} differs from the release AAR")


def stage_release(aar, pom, bindings, llvm_nm, version, output, *, apk=None):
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
        if apk is not None:
            verify_runtime_apk(staged_aar, apk)

        receipt = {
            "version": version,
            "coordinates": f"co.mp:mp-sdk:{version}",
            "abis": list(ABI_ELF),
            "sha256": {name: file_checksum(checkout / name) for name in FILES},
        }
        if apk is not None:
            receipt["instrumentation_apk"] = {"sha256": file_checksum(apk)}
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
    parser.add_argument("--apk", type=Path, help="scan the instrumentation APK and compare its SDK with the AAR")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        version = verify_sdk_versions(REPO, read_workspace_versions(REPO))
        bindings = ANDROID / "src/main/kotlin/co/mp/sdk/mp_sdk_ffi.kt"
        stage_release(args.aar, args.pom, bindings, args.llvm_nm, version, args.output, apk=args.apk)
    except (BadZipFile, ElementTree.ParseError, OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Android JitPack staging failed: {error}\n")
    print(f"Staged Android JitPack release {version} in {args.output}")


if __name__ == "__main__":
    main()
