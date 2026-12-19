"""Regression tests for staging the Web host SDK on npm."""

from hashlib import sha256
import json
from pathlib import Path
import tarfile
from tempfile import TemporaryDirectory
import unittest

from stage_web_sdk_release import stage_release


class WebSdkReleaseTest(unittest.TestCase):
    """Build a small ESM package through the same npm entry point as production."""

    def setUp(self):
        """Provide the development manifest and a fixture build with a fresh output."""
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.package = self.root / "web"
        self.package.mkdir()
        self.manifest = self.package / "package.json"
        self.source = {
            "name": "@mp/host-web",
            "version": "0.2.0",
            "private": True,
            "type": "module",
            "exports": {".": {"import": "./dist/index.js", "types": "./dist/index.d.ts"}},
            "files": ["dist"],
            "scripts": {"build": "node build.mjs"},
        }
        self.manifest.write_text(json.dumps(self.source))
        (self.package / "build.mjs").write_text(
            "import {mkdirSync, writeFileSync} from 'node:fs';\n"
            "import {join} from 'node:path';\n"
            "const directory = process.argv.at(-1);\n"
            "mkdirSync(directory, {recursive: true});\n"
            "writeFileSync(join(directory, 'index.js'), 'export const ready = true;\\n');\n"
            "writeFileSync(join(directory, 'index.d.ts'), 'export const ready: boolean;\\n');\n"
        )
        self.registry = "https://packages.example.test/npm/"
        self.output = self.root / "release"

    def test_stages_publishable_private_registry_tarball_at_the_core_version(self):
        """Keep the checkout private while packaging an installable release clone."""
        stage_release(self.package, self.registry, "0.2.0", self.output)
        archive = self.output / "mp-host-web-0.2.0.tgz"
        self.assertTrue(archive.is_file(), "npm release tarball missing")
        with tarfile.open(archive, "r:gz") as package:
            metadata = json.load(package.extractfile("package/package.json"))
            self.assertEqual(metadata["version"], "0.2.0")
            self.assertFalse(metadata.get("private", False))
            self.assertEqual(metadata["publishConfig"], {"registry": self.registry, "access": "restricted"})
            self.assertTrue(package.getmember("package/dist/index.js").isfile())
            self.assertTrue(package.getmember("package/dist/index.d.ts").isfile())
        self.assertEqual(json.loads(self.manifest.read_text()), self.source)
        receipt = json.loads((self.output / "receipt.json").read_text())
        self.assertEqual(receipt["sha256"], sha256(archive.read_bytes()).hexdigest())

    def test_refuses_public_or_credential_bearing_registries(self):
        """Require a private destination without saving registry credentials in the package."""
        for url in ("https://registry.npmjs.org/", "https://user:token@packages.example.test/"):
            with self.subTest(url=url):
                with self.assertRaisesRegex(ValueError, "Expected a private HTTPS registry"):
                    stage_release(self.package, url, "0.2.0", self.output)
        self.assertFalse(self.output.exists())

    def test_refuses_source_version_drift(self):
        """Fail before building when the package version differs from the Rust core."""
        with self.assertRaisesRegex(ValueError, "Expected Web host manifest for @mp/host-web@0.2.1"):
            stage_release(self.package, self.registry, "0.2.1", self.output)
        self.assertFalse(self.output.exists())

    def test_missing_type_export_fails_without_leaving_a_release(self):
        """Reject a tarball that omits the advertised declaration file."""
        self.source["exports"]["."]["types"] = "./dist/missing.d.ts"
        self.manifest.write_text(json.dumps(self.source))
        with self.assertRaisesRegex(ValueError, "lacks a valid types export"):
            stage_release(self.package, self.registry, "0.2.0", self.output)
        self.assertFalse(self.output.exists())
