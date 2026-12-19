#!/usr/bin/env python3
"""Run the native Dimina bridge XCTest against the existing loopback distribution fixture."""

import argparse
import json
import plistlib
import subprocess
import tempfile
from pathlib import Path
from urllib.parse import urlsplit
from zipfile import ZipFile


def catalog_package(original, output, data, probe):
    """Adds the same launch hook Android uses to an already compiled Dimina sample."""
    ident = json.loads(data)["envelope"]["appId"].encode("ascii")
    hook = probe.replace(b"__BRIDGE_FIXTURE_CATALOG__", data).replace(b"__LAUNCH_FIXTURE_APP__", ident)
    with ZipFile(original) as source, ZipFile(output, "w") as dest:
        for entry in source.infolist():
            body = source.read(entry)
            if entry.filename == "main/logic.js":
                launch, newline, pages = body.partition(b"\n")
                empty = b"App({})"
                if not newline or launch.count(empty) != 1:
                    raise ValueError("The expected compiled Dimina App({}) entry changed")
                body = launch.replace(empty, b"App({onLaunch:" + hook + b"})", 1) + newline + pages
            dest.writestr(entry, body)


def run_xctest(args, environment, test_case):
    """Run one contract with only its ephemeral loopback addresses in the runner plist."""
    test_run = plistlib.loads(args.xctestrun.read_bytes())
    if "TestConfigurations" in test_run:
        targets = (target for item in test_run["TestConfigurations"] for target in item["TestTargets"])
    else:
        targets = (target for name, target in test_run.items() if not name.startswith("__"))
    for target in targets:
        target.setdefault("EnvironmentVariables", {}).update(environment)
    with tempfile.NamedTemporaryFile(dir=args.xctestrun.parent, suffix=".xctestrun") as staged:
        plistlib.dump(test_run, staged)
        staged.flush()
        subprocess.run([
            "xcodebuild", "test-without-building", "-xctestrun", staged.name,
            "-destination", f"platform=iOS Simulator,id={args.simulator}",
            "-parallel-testing-enabled", "NO", "-only-testing:" + test_case,
            "-resultBundlePath", str(args.result),
        ], check=True)


def run(args, stage):
    """Start mock distribution and pass its loopback origin to the selected XCTest."""
    fixture = Path(__file__).resolve().parents[2] / "mock-dist/server.mjs"
    package = args.native_package
    platform = []
    environment = {}
    if args.catalog:
        demo = fixture.parents[1]
        catalog = demo.parents[1] / "sdk/tests/bridge-fixtures/catalog.json"
        platform = ["--bridge-catalog", "--bridge-platform", "ios"]
        environment["MP_HOST_BRIDGE_CATALOG_PATH"] = str(catalog)
        if args.catalog == "full":
            package = stage / "catalog.zip"
            probe = (demo / "bridge-probe/on-launch-catalog.js").read_bytes().strip()
            catalog_package(args.native_package, package, catalog.read_bytes(), probe)
            platform += ["--developer-key", str(args.developer_key), "--developer-cert", str(args.developer_cert)]
            environment["SSL_CERT_FILE"] = str(args.catalog_ca.resolve())
    with subprocess.Popen([
        "node", str(fixture), "--native-package", str(package), "--web-assets", str(args.web_assets),
        "--port", "0", *platform,
    ], stdout=subprocess.PIPE, text=True) as server:
        try:
            origin = server.stdout.readline().strip()
            if args.catalog == "full":
                addresses = json.loads(origin)
                origin = addresses["origin"]
                tls = urlsplit(addresses["developerOrigin"])
                if tls.scheme != "https" or tls.hostname != "localhost" or not tls.port:
                    raise RuntimeError("loopback HTTPS fixture did not start")
                environment["MP_HOST_BRIDGE_CATALOG_TLS"] = addresses["developerOrigin"]
            endpoint = urlsplit(origin)
            if endpoint.scheme != "http" or endpoint.hostname != "127.0.0.1" or not endpoint.port:
                raise RuntimeError("loopback distribution fixture did not start")
            environment["MP_HOST_BRIDGE_FIXTURE_ORIGIN"] = origin
            case = "BridgeTests/testPublishedLaunchAndRefusalFromDiminaContainer"
            if args.streams:
                case = "BridgeTests/testDiminaStreamsOnlyToTheCurrentLaunchRoute"
            if args.performance:
                environment["MP_HOST_BRIDGE_PERF"] = "1"
                case = "BR06PerformanceTests"
            if args.catalog:
                method = "testCompleteSharedCatalog" if args.catalog == "full" else "testReducedCatalogSurface"
                case = f"BridgeCatalogTests/{method}"
            run_xctest(args, environment, f"MiniAppHostBridgeUITests/{case}")
        finally:
            if server.poll() is None:
                server.terminate()


def main():
    """Read prepared build artifacts without reading host credentials."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--xctestrun", type=Path, required=True)
    parser.add_argument("--simulator", required=True)
    parser.add_argument("--native-package", type=Path, required=True)
    parser.add_argument("--web-assets", type=Path, required=True)
    parser.add_argument("--result", type=Path, required=True)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--performance", action="store_true")
    mode.add_argument("--streams", action="store_true")
    mode.add_argument("--catalog", choices=("full", "reduced"))
    parser.add_argument("--catalog-ca", type=Path)
    parser.add_argument("--developer-key", type=Path)
    parser.add_argument("--developer-cert", type=Path)
    args = parser.parse_args()
    if args.catalog == "full" and not all((args.catalog_ca, args.developer_key, args.developer_cert)):
        parser.error("--catalog full requires --catalog-ca, --developer-key and --developer-cert")
    with tempfile.TemporaryDirectory(prefix="ios-catalog-") as directory:
        run(args, Path(directory))


if __name__ == "__main__":
    main()
