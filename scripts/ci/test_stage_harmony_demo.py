"""Exercise the Harmony HAR source assembly through the demo CLI."""

import json
import os
from pathlib import Path
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest


STAGER = Path(__file__).resolve().parents[2] / "examples/host-demo/harmony/scripts/stage-demo.py"


class StageHarmonyDemoTest(unittest.TestCase):
    """Keep the package manifests aligned with the workspace SDK version."""

    def setUp(self):
        """Create only the vendor files and native build boundary needed by the CLI."""
        temporary = TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.dimina = self.root / "dimina"
        for name in ("cmake", "native", "third_party", "harmony/hvigor", "harmony/dimina", "shared/jssdk"):
            (self.dimina / name).mkdir(parents=True)
        (self.dimina / "LICENSE").write_text("fixture\n", encoding="utf-8")
        (self.dimina / "shared/jssdk/main.zip").touch()
        (self.dimina / "harmony/dimina/oh-package.json5").write_text('{"version":"1.8.0"}', encoding="utf-8")
        (self.dimina / "harmony/build-profile.json5").write_text(
            '{"app":{"products":[{"name":"default"}]}}', encoding="utf-8"
        )
        module = self.dimina / "harmony/dimina"
        (module / "build-profile.json5").write_text(
            '{"buildOption":{"externalNativeOptions":{"path":"./src/main/cpp/CMakeLists.txt"}}}',
            encoding="utf-8",
        )
        cpp = module / "src/main/cpp"
        memmap = cpp / "upstream/core/shared/platform/common/posix/posix_memmap.c"
        memmap.parent.mkdir(parents=True)
        memmap.write_text("int os_mmap(void) { return 0; }\n", encoding="utf-8")
        (cpp / "CMakeLists.txt").write_text(
            'cmake_minimum_required(VERSION 3.15)\n'
            'project(quickjs LANGUAGES C CXX)\n'
            'add_compile_options(-march=armv8-a -O3)\n'
            'file(WRITE "${CMAKE_CURRENT_BINARY_DIR}/stub.c" "int exported(void) { return 1; }\\n")\n'
            'add_library(dimina SHARED "${CMAKE_CURRENT_BINARY_DIR}/stub.c")\n'
            'add_library(dimina_wamr STATIC upstream/core/shared/platform/common/posix/posix_memmap.c)\n',
            encoding="utf-8",
        )

        self.libraries = self.root / "native"
        for abi, machine in (("arm64-v8a", 183), ("x86_64", 62)):
            directory = self.libraries / abi
            directory.mkdir(parents=True)
            (directory / "libmp_sdk_napi.so").write_bytes(
                b"\x7fELF\x02\x01" + bytes(10) + struct.pack("<HH", 3, machine)
            )

        tool = self.root / "cargo"
        tool.write_text(
            '#!/bin/sh\n[ "$1" = metadata ] || exit 2\nprintf "%s\\n" "$HARMONY_CARGO_METADATA"\n',
            encoding="utf-8",
        )
        tool.chmod(0o700)
        self.output = self.root / "staged"

    def stage(self, harmony_version="0.2.3"):
        """Run the standard CLI with a controlled Cargo metadata response."""
        packages = [
            {"name": "mp-sdk-core", "version": "0.2.3"},
            {"name": "mp-sdk-c-abi-core", "version": "0.2.3"},
            {"name": "mp-sdk-harmony", "version": harmony_version},
        ]
        return subprocess.run(
            [sys.executable, str(STAGER), "--dimina-source", str(self.dimina),
             "--napi-out", str(self.libraries), "--out", str(self.output)],
            capture_output=True,
            text=True,
            env={
                **os.environ,
                "PATH": f"{self.root}{os.pathsep}{os.environ['PATH']}",
                "HARMONY_CARGO_METADATA": json.dumps({"packages": packages}),
            },
        )

    def test_both_sdk_and_native_type_manifests_use_the_core_version(self):
        """Build package metadata for a release after 0.1.0."""
        result = self.stage()
        self.assertEqual(result.returncode, 0, result.stderr)
        project = self.output / "harmony"
        for manifest in (
            "mp_sdk/oh-package.json5",
            "mp_sdk_dimina/oh-package.json5",
            "mp_sdk/src/main/cpp/types/libmp_sdk_napi/oh-package.json5",
        ):
            with self.subTest(manifest=manifest):
                value = json.loads((project / manifest).read_text(encoding="utf-8"))
                self.assertEqual(value["version"], "0.2.3")

    def test_drift_stops_before_leaving_a_project(self):
        """Reject mismatched native crate metadata before writing output."""
        result = self.stage(harmony_version="0.2.2")
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("mp-sdk-harmony: expected 0.2.3, found 0.2.2", result.stderr)
        self.assertFalse(self.output.exists())

    def test_staged_native_build_uses_the_selected_abi_without_editing_vendor_cmake(self):
        """Configure both ABI build paths through the CMake entry selected by Hvigor."""
        result = self.stage()
        self.assertEqual(result.returncode, 0, result.stderr)
        staged_module = self.output / "harmony/dimina"
        profile = json.loads((staged_module / "build-profile.json5").read_text(encoding="utf-8"))
        native = profile["buildOption"]["externalNativeOptions"]
        self.assertEqual(native.get("abiFilters"), ["arm64-v8a", "x86_64"])
        vendor_cmake = "src/main/cpp/CMakeLists.txt"
        self.assertEqual(
            (staged_module / vendor_cmake).read_bytes(),
            (self.dimina / "harmony/dimina" / vendor_cmake).read_bytes(),
        )
        for abi in native["abiFilters"]:
            with self.subTest(abi=abi):
                build = self.root / abi
                configured = subprocess.run(
                    ["cmake", "-S", str((staged_module / native["path"]).parent), "-B", str(build),
                     f"-DOHOS_ARCH={abi}", "-DCMAKE_EXPORT_COMPILE_COMMANDS=ON"],
                    capture_output=True, text=True,
                )
                self.assertEqual(configured.returncode, 0, configured.stdout + configured.stderr)
                commands = json.loads((build / "compile_commands.json").read_text(encoding="utf-8"))
                self.assertEqual(len(commands), 2)
                for entry in commands:
                    self.assertIn("-O3", entry["command"])
                    self.assertEqual("-march=armv8-a" in entry["command"], abi == "arm64-v8a")
                    self.assertEqual(
                        "-include asm/mman.h" in entry["command"],
                        abi == "x86_64" and Path(entry["file"]).name == "posix_memmap.c",
                    )
