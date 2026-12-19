#!/usr/bin/env python3
"""Verify the image fixture launcher without a Docker daemon."""

import json
import os
from pathlib import Path
import stat
import subprocess
import tempfile
import unittest

LAUNCHER = Path(__file__).with_name("im-gateway-container-node.sh")


class GatewayImageLauncher(unittest.TestCase):
    """Exercise the command and mount handed off to Docker."""

    def setUp(self):
        """Provision private fixture files and a Docker command recorder."""
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.fixture = root / "private fixture"
        self.fixture.mkdir(mode=0o700)
        self.output = root / "docker.json"
        fake = root / "docker"
        fake.write_text(
            "#!/usr/bin/env python3\n"
            "import json, os, sys\n"
            "with open(os.environ['DOCKER_CALL'], 'w') as output:\n"
            "    json.dump(sys.argv[1:], output)\n"
            "with open(os.environ['DOCKER_CALL'] + '.env', 'w') as output:\n"
            "    json.dump({key: os.getenv(key) for key in ('DATABASE_URL', 'REDIS_URL', 'DEVICE_TOKEN_VAULT_ADDR')}, output)\n"
        )
        fake.chmod(0o755)
        kernel = root / "uname"
        kernel.write_text('#!/bin/sh\nprintf "%s\\n" "$FIXTURE_KERNEL"\n')
        kernel.chmod(0o755)
        self.env = {
            "PATH": f"{root}{os.pathsep}{os.environ['PATH']}",
            "DOCKER_CALL": str(self.output),
            "FIXTURE_KERNEL": "Linux",
            "MP_TEST_STANDALONE_GATEWAY_IMAGE": "fixture/im:v2",
            "DATABASE_URL": "postgresql://fixture:private-value@127.0.0.1/fixture",
            "SERVER_PORT": "8081",
            "REDIS_URL": "redis://127.0.0.1:6379/",
            "MP_WIRE2_ENVELOPE_V2_HOSTS": '[{"app_ref":"fixture name"}]',
        }
        self.files = {
            "IM_JWT_KEY_FILE": "im-jwt.key",
            "MP_WIRE2_SIGNED_KEYSET": "keyset.json",
            "TLS_CERT_PATH": "cert.pem",
            "TLS_KEY_PATH": "tls.key",
        }
        for var, name in self.files.items():
            path = self.fixture / name
            path.write_text(f"test file {name}\n")
            path.chmod(0o600)
            self.env[var] = str(path)

    def launch(self):
        """Run the same entry point used by the Wire2 process contract."""
        return subprocess.run(
            ["bash", str(LAUNCHER)], env=self.env, capture_output=True, text=True
        )

    def test_runs_the_built_image_and_mounts_readable_fixture_keys(self):
        result = self.launch()
        self.assertEqual(result.returncode, 0, result.stderr)
        args = json.loads(self.output.read_text())
        self.assertEqual(args[0], "run")
        self.assertEqual(args[-1], "fixture/im:v2")
        self.assertIn("--rm", args)
        self.assertIn("--pull=never", args)
        self.assertEqual(args[args.index("--network") + 1], "host")
        self.assertNotIn("--user", args)
        self.assertIn("SERVER_HOST=127.0.0.1", args)
        self.assertIn("DATABASE_URL", args)
        self.assertNotIn("private-value", " ".join(args))
        self.assertIn("MP_WIRE2_ENVELOPE_V2_HOSTS", args)

        mount = args[args.index("--volume") + 1]
        directory, target, mode = mount.split(":")
        self.assertEqual((target, mode), ("/run/mp-im-fixture", "ro"))
        mounted = Path(directory)
        self.assertEqual(mounted.parent, self.fixture)
        self.assertEqual(stat.S_IMODE(mounted.stat().st_mode), 0o755)
        for var, name in self.files.items():
            with self.subTest(var=var):
                self.assertIn(f"{var}={target}/{name}", args)
                copy = mounted / name
                self.assertEqual(copy.read_text(), Path(self.env[var]).read_text())
                self.assertEqual(stat.S_IMODE(copy.stat().st_mode), 0o444)

    def test_missing_tls_key_fails_before_docker(self):
        del self.env["TLS_KEY_PATH"]
        result = self.launch()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("TLS_KEY_PATH", result.stderr)
        self.assertFalse(self.output.exists())

    def test_docker_desktop_runs_with_a_loopback_published_port(self):
        self.env["FIXTURE_KERNEL"] = "Darwin"
        self.env["DEVICE_TOKEN_VAULT_ADDR"] = "http://localhost:8200"
        result = self.launch()
        self.assertEqual(result.returncode, 0, result.stderr)
        args = json.loads(self.output.read_text())
        self.assertIn("--publish", args)
        self.assertEqual(args[args.index("--publish") + 1], "127.0.0.1:8081:8081")
        self.assertIn("SERVER_HOST=0.0.0.0", args)
        self.assertNotIn("host", args)
        self.assertNotIn("private-value", " ".join(args))
        passed_env = json.loads(self.output.with_suffix(".json.env").read_text())
        self.assertEqual(
            passed_env["DATABASE_URL"],
            "postgresql://fixture:private-value@host.docker.internal/fixture",
        )
        self.assertEqual(passed_env["REDIS_URL"], "redis://host.docker.internal:6379/")
        self.assertEqual(passed_env["DEVICE_TOKEN_VAULT_ADDR"], "http://host.docker.internal:8200")

    def test_docker_desktop_rejects_a_nonlocal_database_without_logging_its_url(self):
        self.env["FIXTURE_KERNEL"] = "Darwin"
        self.env["DATABASE_URL"] = "postgresql://fixture:private-value@example.invalid/db"
        result = self.launch()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("requires a loopback DATABASE_URL", result.stderr)
        self.assertNotIn("private-value", result.stderr)
        self.assertFalse(self.output.exists())


if __name__ == "__main__":
    unittest.main()
