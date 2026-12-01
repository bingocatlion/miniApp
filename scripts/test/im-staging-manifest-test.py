"""Contract for the rendered Kubernetes manifests and the independent gateway entry point."""

import subprocess
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]


def render(directory):
    """Render with the same Kustomize transformer used by the deployment command."""
    result = subprocess.run(
        ["kubectl", "kustomize", str(ROOT / "deploy/staging" / directory)],
        check=True,
        capture_output=True,
        text=True,
    )
    return {
        (item["kind"], item["metadata"]["name"]): item
        for item in yaml.safe_load_all(result.stdout)
    }


class GatewayManifestTest(unittest.TestCase):
    """Checks the compatibility and standalone variants of the same gateway."""

    @classmethod
    def setUpClass(cls):
        """Render both variants once and select the standalone gateway container."""
        cls.hosted = render("im")
        cls.standalone = render("im-standalone")
        cls.deployment = cls.standalone["Deployment", "mp-im"]
        cls.pod = cls.deployment["spec"]["template"]["spec"]
        (cls.gateway,) = cls.pod["containers"]
        cls.env = {item["name"]: item for item in cls.gateway["env"]}
        cls.mounts = {item["name"]: item for item in cls.gateway.get("volumeMounts", [])}
        cls.volumes = {item["name"]: item for item in cls.pod.get("volumes", [])}

    def test_standalone_uses_the_image_entry_point(self):
        """The independent image starts its own binary on the expected port."""
        self.assertEqual(self.gateway["image"], "mp-im-gateway:staging-placeholder")
        self.assertNotIn("command", self.gateway)
        self.assertNotIn("args", self.gateway)
        self.assertNotIn("MP_ROLE", self.env)
        self.assertNotIn("JWT_SECRET_IM", self.env)
        self.assertEqual(self.env["SERVER_HOST"]["value"], "0.0.0.0")
        self.assertEqual(self.env["SERVER_PORT"]["value"], "8081")
        self.assertEqual(self.env["APP_TLS_ENABLED"]["value"], "false")
        hosted = self.hosted["Deployment", "mp-im"]["spec"]["template"]["spec"]
        self.assertEqual(hosted["containers"][0]["image"], "mp-server:staging-placeholder")
        self.assertEqual(hosted["containers"][0]["args"][0], "serve")

    def test_standalone_loads_only_the_required_signing_files(self):
        """Mount the raw JWT key and public signed key set with distinct sources."""
        identity = self.pod["securityContext"]
        self.assertTrue(identity["runAsNonRoot"])
        self.assertEqual(identity["runAsUser"], 10001)
        self.assertEqual(identity["runAsGroup"], identity["fsGroup"])
        sources = (
            (
                "IM_JWT_KEY_FILE", "/run/secrets/mp-im/im-jwt.key", "gateway-signing",
                "secret", "secretName", "mp-im-gateway-signing",
            ),
            (
                "MP_WIRE2_SIGNED_KEYSET", "/etc/mp-im/wire2/keyset.json", "wire-keyset",
                "configMap", "name", "mp-im-wire-keyset",
            ),
        )
        for name, path, source, kind, resource_field, resource_name in sources:
            with self.subTest(setting=name):
                mount = self.mounts[source]
                volume = self.volumes[source][kind]
                path = Path(path)
                self.assertEqual(self.env[name]["value"], str(path))
                self.assertEqual(mount["mountPath"], str(path.parent))
                self.assertTrue(mount["readOnly"])
                self.assertEqual(volume[resource_field], resource_name)
                self.assertEqual(volume["items"], [{"key": path.name, "path": path.name}])
        self.assertEqual(self.volumes["gateway-signing"]["secret"]["defaultMode"], 0o440)
        for name in ("DATABASE_URL", "REDIS_URL", "MP_WIRE2_SERVER_STATIC_KEYS"):
            self.assertEqual(
                self.env[name]["valueFrom"]["secretKeyRef"],
                {"name": "mp-im-runtime", "key": name},
            )

    def test_standalone_keeps_the_two_replica_wire2_service_contract(self):
        """Both replicas use unique node identity and the same service and edge routes."""
        self.assertEqual(self.deployment["metadata"]["namespace"], "mp")
        self.assertEqual(self.deployment["spec"]["replicas"], 2)
        self.assertEqual(
            self.env["MP_IM_POD_UID"]["valueFrom"]["fieldRef"]["fieldPath"],
            "metadata.uid",
        )
        self.assertEqual(self.env["UPDATES_CLUSTER_TOTAL_SHARDS"]["value"], "2")
        self.assertNotIn("UPDATES_CLUSTER_NODE_ID", self.env)
        self.assertEqual(self.gateway["ports"], [{"containerPort": 8081, "name": "http-wire2"}])
        for probe, path in (("startupProbe", "live"), ("readinessProbe", "ready"),
                            ("livenessProbe", "live")):
            self.assertEqual(
                self.gateway[probe]["httpGet"],
                {"path": f"/api/v1/health/{path}", "port": "http-wire2"},
            )
        for kind in ("Service", "Ingress"):
            self.assertEqual(self.standalone[kind, "mp-im"], self.hosted[kind, "mp-im"])
        ingress = self.standalone["Ingress", "mp-im"]["spec"]
        paths = ingress["rules"][0]["http"]["paths"]
        self.assertEqual({item["path"] for item in paths}, {"/ws/integrated", "/v2/wire/keyset"})
        for item in paths:
            self.assertEqual(
                item["backend"]["service"], {"name": "mp-im", "port": {"name": "http-wire2"}}
            )

    def test_standalone_probes_readiness_during_the_gateway_drain(self):
        """Observe the readiness failure within the five-second shutdown window."""
        readiness = self.gateway["readinessProbe"]
        self.assertEqual(readiness["periodSeconds"], 2)
        self.assertEqual(readiness["failureThreshold"], 1)
        self.assertEqual(self.pod["terminationGracePeriodSeconds"], 30)

    def test_standalone_device_token_vault_settings_reference_an_optional_secret(self):
        """A deployment can grant Vault read access without embedding key material."""
        for name in (
            "DEVICE_TOKEN_KEY_PROVIDER",
            "DEVICE_TOKEN_VAULT_ADDR",
            "DEVICE_TOKEN_VAULT_TOKEN",
            "DEVICE_TOKEN_VAULT_MOUNT",
            "DEVICE_TOKEN_VAULT_PATH",
            "VAULT_NAMESPACE",
        ):
            with self.subTest(setting=name):
                self.assertEqual(
                    self.env[name]["valueFrom"]["secretKeyRef"],
                    {"name": "mp-im-device-token-vault", "key": name, "optional": True},
                )
                self.assertNotIn("value", self.env[name])

    def test_standalone_push_kms_uses_a_separate_optional_secret(self):
        """Transit permissions and device-token KV permissions have independent credentials."""
        self.assertEqual(
            self.gateway["envFrom"],
            [
                {"configMapRef": {"name": "mp-im-config"}},
                {"secretRef": {"name": "mp-im-push-kms", "optional": True}},
            ],
        )


if __name__ == "__main__":
    unittest.main()
