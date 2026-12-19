#!/usr/bin/env python3
"""Stage the local Harmony host, independent SDK HARs and pinned Dimina source."""

import argparse
import json
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib


DEMO = Path(__file__).resolve().parents[1]
REPO = DEMO.parents[2]
sys.path.insert(0, str(REPO / "scripts/ci"))
from verify_sdk_versions import read_workspace_versions, verify_version

SDK = REPO / "sdk/bindings-harmony/ets"
LIBRARY = "libmp_sdk_napi.so"
ABIS = {"arm64-v8a": 183, "x86_64": 62}
IGNORED = shutil.ignore_patterns(
    ".DS_Store", ".git", ".hvigor", ".idea", "build", "oh_modules", "local.properties"
)
HAR_DEPENDENCIES = {
    "@mp/sdk": "file:../mp_sdk",
    "@didi-dimina/dimina": "file:../dimina",
}


def write_json(path, value):
    """Writes a valid JSON subset of JSON5, creating the resource path."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def hvigor_tasks(path, task):
    """Selects the stock DevEco task without introducing custom build hooks."""
    (path / "hvigorfile.ts").write_text(
        f"import {{ {task} }} from '@ohos/hvigor-ohos-plugin';\n"
        f"export default {{ system: {task}, plugins: [] }};\n",
        encoding="utf-8",
    )


def module_defaults(path, deps, task, *, main="", version="0.1.0"):
    """Writes the module package manifest and stage-mode build profile."""
    hvigor_tasks(path, task)
    write_json(path / "build-profile.json5", {"apiType": "stageMode", "targets": [{"name": "default"}]})
    write_json(path / "oh-package.json5", {
        "name": path.name if not main else f"@mp/{path.name[3:].replace('_', '-')}",
        "version": version,
        "main": main,
        "dependencies": deps,
    })


def stage_har(project, name, files, deps, version):
    """Assembles an ArkTS HAR source module and exports its public SDK files."""
    module = project / name
    ets = module / "src/main/ets"
    ets.mkdir(parents=True)
    module_defaults(module, deps, "harTasks", main="Index.ets", version=version)
    write_json(module / "src/main/module.json5", {
        "module": {"name": name, "type": "har", "deviceTypes": ["default", "tablet"]},
    })
    (module / "Index.ets").write_text(
        "".join(f"export * from './src/main/ets/{Path(name).stem}';\n" for name in files),
        encoding="utf-8",
    )
    for name in files:
        shutil.copy2(SDK / name, ets)
    return module


def stage_sdk(project, libraries, version):
    """Separates the independent SDK HAR from the optional Dimina integration HAR."""
    sdk = stage_har(
        project, "mp_sdk", ("MpSdk.ets", "HarmonySecureStorage.ets", "BridgeEvents.ets"),
        {LIBRARY: "file:./src/main/cpp/types/libmp_sdk_napi"},
        version,
    )
    types = sdk / "src/main/cpp/types"
    types.mkdir(parents=True)
    shutil.copytree(SDK / "types/libmp_sdk_napi", types / "libmp_sdk_napi")
    native_manifest = types / "libmp_sdk_napi/oh-package.json5"
    metadata = json.loads(native_manifest.read_text(encoding="utf-8"))
    metadata["version"] = version
    write_json(native_manifest, metadata)
    for abi, library in libraries.items():
        destination = sdk / "libs" / abi
        destination.mkdir(parents=True)
        shutil.copy2(library, destination)
    integration = stage_har(
        project, "mp_sdk_dimina", ("MpMiniProgramHost.ets", "MpExtModules.ets"), HAR_DEPENDENCIES,
        version,
    )
    extensions = integration / "src/main/ets/MpExtModules.ets"
    source = extensions.read_text(encoding="utf-8")
    if source.count("'./MpSdk'") != 1:
        raise ValueError("Dimina bridge SDK import changed")
    extensions.write_text(source.replace("'./MpSdk'", "'@mp/sdk'"), encoding="utf-8")


def stage_launcher_icon(out):
    """Writes a small original RGB launcher icon using only the standard library."""
    size = 192
    background = bytes((36, 90, 207))
    foreground = bytes((255, 255, 255))
    rows = [
        b"\x00" + b"".join(
            foreground if (32 <= x < 160 and 42 <= y < 126)
            or (50 <= x < 75 and 126 <= y < 146 and y - 126 <= 75 - x)
            else background
            for x in range(size)
        )
        for y in range(size)
    ]

    def png_chunk(name, data):
        return struct.pack(">I", len(data)) + name + data + struct.pack(">I", zlib.crc32(name + data))

    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(b"\x89PNG\r\n\x1a\n" + png_chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0))
                    + png_chunk(b"IDAT", zlib.compress(b"".join(rows))) + png_chunk(b"IEND", b""))


def stage_entry(project):
    """Creates a launchable Stage entry with only the Internet permission."""
    entry = project / "entry"
    shutil.copytree(DEMO / "entry", entry, ignore=IGNORED)
    module_defaults(entry, {
        **HAR_DEPENDENCIES,
        "@mp/sdk-dimina": "file:../mp_sdk_dimina",
        "libdimina.so": "file:../dimina/src/main/cpp/types/libdimina",
    }, "hapTasks")
    write_json(entry / "src/main/module.json5", {
        "module": {
            "name": "entry",
            "type": "entry",
            "mainElement": "EntryAbility",
            "deviceTypes": ["phone", "tablet"],
            "deliveryWithInstall": True,
            "installationFree": False,
            "pages": "$profile:main_pages",
            "abilities": [{
                "name": "EntryAbility",
                "launchType": "singleton",
                "srcEntry": "./ets/entryability/EntryAbility.ets",
                "label": "$string:app_name",
                "icon": "$media:app_icon",
                "startWindowIcon": "$media:app_icon",
                "startWindowBackground": "$color:start_window_background",
                "exported": True,
                "skills": [{
                    "entities": ["entity.system.home"],
                    "actions": ["action.system.home"],
                }],
            }],
            "requestPermissions": [{"name": "ohos.permission.INTERNET"}],
        },
    })
    write_json(entry / "src/main/resources/base/profile/main_pages.json", {"src": ["pages/Index"]})
    write_json(entry / "src/main/resources/base/element/color.json", {
        "color": [{"name": "start_window_background", "value": "#FFFFFF"}],
    })
    write_json(project / "AppScope/app.json5", {"app": {
        "bundleName": "com.miniprogram.hostdemo",
        "vendor": "example",
        "versionCode": 1,
        "versionName": "0.1.0",
        "label": "$string:app_name",
        "icon": "$media:app_icon",
    }})
    write_json(project / "AppScope/resources/base/element/string.json", {
        "string": [{"name": "app_name", "value": "小程序与 IM"}],
    })
    stage_launcher_icon(project / "AppScope/resources/base/media/app_icon.png")


def stage_dimina(vendor, project):
    """Copies the vendor module and selects the demo's dual-ABI build entry."""
    dimina = project / "dimina"
    shutil.copytree(vendor / "harmony/dimina", dimina, ignore=IGNORED)
    shutil.copytree(vendor / "shared/jssdk", dimina / "src/main/resources/rawfile/jssdk",
                    dirs_exist_ok=True, ignore=IGNORED)
    profile = dimina / "build-profile.json5"
    source = profile.read_text(encoding="utf-8")
    vendor_path = '"./src/main/cpp/CMakeLists.txt"'
    if source.count(vendor_path) != 1 or '"abiFilters"' in source:
        raise ValueError("Dimina native build profile changed")
    profile.write_text(source.replace(
        vendor_path, f'"./src/main/cpp/host-build/CMakeLists.txt",\n      "abiFilters": {json.dumps(list(ABIS))}',
    ), encoding="utf-8")
    build = dimina / "src/main/cpp/host-build"
    build.mkdir()
    shutil.copy2(DEMO / "scripts/native/CMakeLists.txt", build)


def stage_project(vendor, libraries, output, version):
    """Constructs the project while retaining the upstream relative CMake layout."""
    project = output / "harmony"
    project.mkdir()
    upstream = vendor / "harmony"
    for directory in ("cmake", "native", "third_party"):
        shutil.copytree(vendor / directory, output / directory, ignore=IGNORED)
    shutil.copy2(vendor / "LICENSE", output)
    stage_dimina(vendor, project)
    shutil.copytree(upstream / "hvigor", project / "hvigor", ignore=IGNORED)
    hvigor_tasks(project, "appTasks")
    write_json(project / "oh-package.json5", {
        "modelVersion": "5.0.0",
        "dependencies": {},
        "overrides": {"@didi-dimina/dimina": "file:./dimina", "@mp/sdk": "file:./mp_sdk"},
    })
    profile = json.loads((upstream / "build-profile.json5").read_text(encoding="utf-8"))
    profile["app"]["products"][0].pop("signingConfig", None)
    profile["modules"] = [{"name": name, "srcPath": f"./{name}"} for name in ("dimina", "mp_sdk", "mp_sdk_dimina")]
    profile["modules"].append({
        "name": "entry", "srcPath": "./entry", "targets": [{"name": "default", "applyToProducts": ["default"]}],
    })
    write_json(project / "build-profile.json5", profile)
    stage_sdk(project, libraries, version)
    stage_entry(project)


def native_libraries(root):
    """Checks both OHOS ELF architectures before staging any files."""
    libraries = {abi: root / abi / LIBRARY for abi in ABIS}
    for abi, path in libraries.items():
        with path.open("rb") as binary:
            header = binary.read(20)
        signature = b"\x7fELF\x02\x01"
        if not header.startswith(signature) or header[16:20] != struct.pack("<HH", 3, ABIS[abi]):
            raise ValueError(f"{path} is not an ELF64 shared object for {abi}")
    return libraries


def main():
    """Checks inputs and stages into a new directory, leaving input worktrees alone."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dimina-source", type=Path, required=True)
    parser.add_argument("--napi-out", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    if args.out.exists() or args.out.is_symlink():
        parser.error("--out must not exist")
    try:
        pkg = args.dimina_source / "harmony/dimina/oh-package.json5"
        if json.loads(pkg.read_text(encoding="utf-8"))["version"] != "1.8.0":
            raise ValueError("expected Dimina 1.8.0")
        if not (args.dimina_source / "shared/jssdk/main.zip").is_file():
            raise ValueError("Dimina's shared/jssdk/main.zip is absent")
        libraries = native_libraries(args.napi_out)
        versions = read_workspace_versions(REPO)
        version = versions["mp-sdk-core"]
        for package in ("mp-sdk-c-abi-core", "mp-sdk-harmony"):
            verify_version(package, version, versions.get(package))
        with tempfile.TemporaryDirectory(prefix=".mp-harmony-", dir=args.out.parent) as temporary:
            candidate = Path(temporary) / "project"
            candidate.mkdir()
            stage_project(args.dimina_source, libraries, candidate, version)
            candidate.rename(args.out)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n")
    print(args.out / "harmony")


if __name__ == "__main__":
    main()
