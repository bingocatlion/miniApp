"""Regression tests for the host SDK version preflight."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from verify_sdk_versions import verify_sdk_versions


class SdkVersionChecks(unittest.TestCase):
    """Exercise version drift independently of the installed toolchains."""

    def setUp(self):
        """Build a consistent release candidate with independent source versions."""
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.version = "0.2.0"
        self.versions = dict.fromkeys(
            ("mp-sdk-core", "mp-sdk-ffi", "mp-sdk-wasm", "mp-sdk-c-abi-core", "mp-sdk-dart-platform"),
            self.version,
        )
        self.sources = {
            "sdk/platforms/web/package.json": '{"name":"@mp/host-web","version":"0.2.0"}\n',
            "sdk/bindings-wasm/package.json": '{"name":"@mp/sdk-wasm","version":"0.2.0"}\n',
            "sdk/platforms/android/gradle.properties": "VERSION_NAME=0.2.0\n",
            "sdk/platforms/android/build.gradle.kts": (
                'publishing {\n    publications {\n        create<MavenPublication>("release") {\n'
                '            groupId = "co.mp"\n            artifactId = "mp-sdk"\n'
                '            version = "0.2.0"\n        }\n    }\n}\n'
            ),
            "sdk/bindings-dart/pubspec.yaml": "name: mp_sdk\nversion: 0.2.0\n",
            "sdk/platforms/flutter/pubspec.yaml": "name: mp_sdk_flutter\nversion: 0.2.0\n",
            "sdk/bindings-dart/android/src/main/kotlin/co/mp/sdk/MpSdkPlugin.kt": (
                '    private const val SDK_VERSION = "0.2.0"\n'
            ),
            "sdk/scripts/build-config.sh": 'export MP_SDK_VERSION="0.2.0"\n',
            "sdk/console-sdk/package.json": '{"name":"@mp/console-sdk","version":"8.0.0"}\n',
            "sdk/miniapp-js/package.json": '{"name":"@mp/miniapp-sdk","version":"9.0.0"}\n',
        }
        for source, contents in self.sources.items():
            self.write_source(source, contents)

    def write_source(self, source, contents):
        """Write a manifest or version declaration into the test checkout."""
        file_path = self.root / source
        file_path.parent.mkdir(parents=True, exist_ok=True)
        file_path.write_text(contents, encoding="utf-8")

    def test_web_host_drift_fails_with_manifest_and_expected_version(self):
        """Expose mismatched versions with the source and both version numbers."""
        self.write_source(
            "sdk/platforms/web/package.json", json.dumps({"name": "@mp/host-web", "version": "0.2.1"})
        )
        with self.assertRaisesRegex(ValueError, r'sdk/platforms/web/package\.json.*0\.2\.0.*0\.2\.1'):
            verify_sdk_versions(self.root, self.versions)

    def test_every_binding_source_must_match_core(self):
        """Reject drift in each binding while allowing the miniapp package's own version."""
        self.assertEqual(verify_sdk_versions(self.root, self.versions), self.version)
        for source, contents in self.sources.items():
            if self.version not in contents:
                continue
            with self.subTest(source=source):
                self.write_source(source, contents.replace(self.version, "0.2.1"))
                try:
                    with self.assertRaisesRegex(ValueError, source):
                        verify_sdk_versions(self.root, self.versions)
                finally:
                    self.write_source(source, contents)

    def test_rust_bindings_must_exist_and_match_the_core_prerelease_line(self):
        """Catch missing or stale native components before package artifacts are built."""
        for package in self.versions.keys() - {"mp-sdk-core"}:
            with self.subTest(package=package):
                with self.assertRaisesRegex(ValueError, package):
                    verify_sdk_versions(self.root, dict(self.versions, **{package: "0.2.1"}))
                with self.assertRaisesRegex(ValueError, package):
                    verify_sdk_versions(self.root, {key: value for key, value in self.versions.items() if key != package})
        with self.assertRaisesRegex(ValueError, r"mp-sdk-core.*0\.x"):
            verify_sdk_versions(self.root, dict.fromkeys(self.versions, "1.0.0"))
