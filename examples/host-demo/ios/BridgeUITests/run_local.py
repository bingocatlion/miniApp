#!/usr/bin/env python3
"""Run the native Dimina bridge XCTest against the existing loopback distribution fixture."""

import argparse
import plistlib
import subprocess
import tempfile
from pathlib import Path
from urllib.parse import urlsplit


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


def run(args):
    """Start mock distribution and pass its loopback origin to the selected XCTest."""
    fixture = Path(__file__).resolve().parents[2] / "mock-dist/server.mjs"
    with subprocess.Popen(
        ["node", str(fixture), "--native-package", str(args.native_package),
         "--web-assets", str(args.web_assets), "--port", "0"],
        stdout=subprocess.PIPE, text=True,
    ) as server:
        try:
            origin = server.stdout.readline().strip()
            endpoint = urlsplit(origin)
            if endpoint.scheme != "http" or endpoint.hostname != "127.0.0.1" or not endpoint.port:
                raise RuntimeError("loopback distribution fixture did not start")
            environment = {"MP_HOST_BRIDGE_FIXTURE_ORIGIN": origin}
            case = "BridgeTests/testPublishedLaunchAndRefusalFromDiminaContainer"
            if args.streams:
                case = "BridgeTests/testDiminaStreamsOnlyToTheCurrentLaunchRoute"
            if args.performance:
                environment["MP_HOST_BRIDGE_PERF"] = "1"
                case = "BR06PerformanceTests"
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
    run(parser.parse_args())


if __name__ == "__main__":
    main()
