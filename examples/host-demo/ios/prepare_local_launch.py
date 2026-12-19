#!/usr/bin/env python3
"""Prepare the tagged Dimina runtime resources and the compiled local sample ZIP."""

import argparse
import hashlib
import json
import shutil
import tarfile
import zipfile
from pathlib import Path, PurePosixPath


DIMINA_ARCHIVE_SHA256 = "57f5d28f3e10117f821a7efecc0ca432fa31168770ade657671d813685d56ffa"


def prepare_resources(archive: Path, compiled_zip: Path) -> None:
    """Stage the two official JSSDK assets and add Dimina's host package metadata."""
    project = Path(__file__).resolve().parent
    generated = project / "Generated"
    generated.mkdir(parents=True, exist_ok=True)
    if hashlib.sha256(archive.read_bytes()).hexdigest() != DIMINA_ARCHIVE_SHA256:
        raise ValueError("expected the official Dimina v1.8.0 source archive")
    # Compile the shared platform ports in the same module as the generated bindings.
    bindings = generated / "Bindings"
    bindings.mkdir(exist_ok=True)
    swift_sdk = project.parents[2] / "sdk/platforms/ios/Sources/MpSdk"
    for name in ("KeychainSecureStorage.swift", "MpFileResourceFacade.swift"):
        shutil.copy2(swift_sdk / name, bindings)
    shutil.copytree(swift_sdk / "NativeMedia", bindings / "NativeMedia", dirs_exist_ok=True)
    with tarfile.open(archive, "r:gz") as tagged_source:
        tagged_source.extractall(generated)
    checkout = generated / "dimina-1.8.0"
    sample = project.parent / "mini-program"
    app_id = json.loads((sample / "project.config.json").read_text())["appid"]
    entry = json.loads((sample / "app.json").read_text())["pages"][0]
    metadata = {"appId": app_id, "name": "宿主演示", "path": entry, "versionCode": 1, "versionName": "1.0.0"}

    runtime_source = checkout / "shared/jssdk"
    runtime_bundle = checkout / "iOS/dimina/Resources/JsSdk.bundle"
    runtime_bundle.mkdir(parents=True, exist_ok=True)
    for filename in ("config.json", "main.zip"):
        shutil.copy2(runtime_source / filename, runtime_bundle / filename)

    # Use the release's core targets in a separate package so SwiftPM only resolves
    # dependencies needed by the local launch demo.
    core_package = generated / "DiminaCore"
    core_package.mkdir(exist_ok=True)
    manifest = (checkout / "Package.swift").read_text()
    map_product = '        .library(name: "DiminaMapAMap", targets: ["DiminaMapAMap"])\n'
    binary_targets = '\n        .binaryTarget(\n            name: "MAMapKit",'
    manifest_footer = "\n    ],\n    // Keep SwiftPM consumers"
    if manifest.count(map_product) != 1 or manifest.count(binary_targets) != 1:
        raise ValueError("unexpected Dimina v1.8.0 Swift package layout")
    core_targets, optional_targets = manifest.replace(map_product, "").split(binary_targets)
    (core_package / "Package.swift").write_text(
        core_targets + optional_targets[optional_targets.index(manifest_footer):]
    )
    for name in ("iOS", "third_party"):
        link = core_package / name
        if not link.is_symlink():
            link.symlink_to(Path("..") / checkout.name / name, target_is_directory=True)

    app_resources = generated / "Resources"
    app_resources.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(compiled_zip) as source:
        for member in source.infolist():
            path = PurePosixPath(member.filename)
            if not path.parts or path.parts[0] != "main" or ".." in path.parts or "\\" in member.filename:
                raise ValueError(f"unexpected compiled ZIP entry: {member.filename}")
        required = {"main/app-config.json", "main/logic.js"}
        if not required.issubset(source.namelist()):
            raise ValueError("compiled ZIP is missing Dimina's app config or service logic")
        with zipfile.ZipFile(app_resources / "HostDemoMiniProgram.zip", "w", zipfile.ZIP_DEFLATED) as output:
            output.writestr("config.json", json.dumps(metadata, ensure_ascii=False))
            for member in source.infolist():
                if not member.is_dir():
                    output.writestr(member.filename, source.read(member))


def main() -> None:
    """Read artifact paths without exposing any host configuration."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dimina_archive", type=Path)
    parser.add_argument("compiled_zip", type=Path)
    args = parser.parse_args()
    prepare_resources(args.dimina_archive, args.compiled_zip)


if __name__ == "__main__":
    main()
