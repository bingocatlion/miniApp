#!/usr/bin/env python3
"""Run Android BD-03 through two real Dimina workers and a loopback distribution fixture."""

import argparse
import json
from pathlib import Path
import select
import subprocess
import tempfile
import time
from urllib.parse import urlsplit
from zipfile import ZIP_DEFLATED, ZipFile


ROOT = Path(__file__).resolve().parents[2]
DEMO = ROOT / "examples/host-demo/android"
APP_A = "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ"
APP_B = "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZY"
ANDROID_TEST = "co.mp.demo.android.HostBridgeAppIdTest"
RUNNER = "co.mp.demo.android.test/androidx.test.runner.AndroidJUnitRunner"


def make_probe_assets(sample_dir, output):
    """Repackage the archived sample with a test-only launch callback and two independent IDs."""
    config = json.loads((sample_dir / "config.json").read_text())
    native_package = sample_dir / f"{config['appId']}.zip"
    hook = (DEMO / "bridge-probe/on-launch.js").read_bytes().strip()
    with ZipFile(native_package) as original:
        code = original.read("main/logic.js")
        launch, newline, remaining = code.partition(b"\n")
        if not newline or launch.count(b"onLaunch(){}") != 1:
            raise ValueError("The expected Dimina sample launch entry changed")
        code = launch.replace(b"onLaunch(){}", b"onLaunch:" + hook, 1) + newline + remaining
        version = int(time.time())
        for app_id in (APP_A, APP_B):
            directory = output / "jsapp" / app_id
            directory.mkdir(parents=True)
            metadata = dict(config, appId=app_id, name="BD-03", versionCode=version, versionName="bd03")
            (directory / "config.json").write_text(json.dumps(metadata))
            with ZipFile(directory / f"{app_id}.zip", "w", compression=ZIP_DEFLATED) as probe:
                for name in original.namelist():
                    probe.writestr(name, code if name == "main/logic.js" else original.read(name))
    return native_package


def run_probe(args, stage):
    """Builds probe-only APKs and starts the fixture on the explicitly chosen local device."""
    assets = stage / "assets"
    native_package = make_probe_assets(args.sample_dir.resolve(), assets)
    subprocess.run([
        str(DEMO / "gradlew"), "--max-workers=2", f"-Pmp.demo.sampleDir={args.sample_dir.resolve()}",
        f"-Pmp.demo.sdkAar={args.sdk_aar.resolve()}",
        f"-Pmp.demo.bridgeAdapterAar={args.adapter_aar.resolve()}",
        f"-Pmp.demo.bridgeProbeAssets={assets}", ":app:assembleDebug", ":app:assembleDebugAndroidTest",
    ], cwd=DEMO, check=True)

    def adb(*command, **options):
        """Keeps every device action on the requested serial."""
        return subprocess.run([args.adb, "-s", args.serial, *command], timeout=120, check=True, **options)

    apk = DEMO / "app/build/outputs/apk"
    adb("install", "-r", str(apk / "debug/app-debug.apk"))
    adb("install", "-r", str(apk / "androidTest/debug/app-debug-androidTest.apk"))
    web = stage / "web"
    (web / APP_A).mkdir(parents=True)
    server = subprocess.Popen([
        "node", str(ROOT / "examples/host-demo/mock-dist/server.mjs"),
        "--native-package", str(native_package), "--web-assets", str(web), "--port", "0",
    ], cwd=ROOT, stdout=subprocess.PIPE, text=True)
    forwarded = None
    try:
        if not select.select([server.stdout], [], [], 10)[0]:
            raise TimeoutError("Loopback distribution fixture did not start")
        origin = urlsplit(server.stdout.readline().strip())
        if origin.scheme != "http" or origin.hostname != "127.0.0.1" or origin.port is None:
            raise RuntimeError("Invalid loopback distribution fixture address")
        port = f"tcp:{origin.port}"
        adb("reverse", "--no-rebind", port, port)
        forwarded = port
        result = adb("shell", "am", "instrument", "-w", "-e", "class", ANDROID_TEST,
                     "-e", "mp_bd03_origin", origin.geturl(), RUNNER, capture_output=True, text=True)
        print(result.stdout, end="")
        if "OK (1 test)" not in result.stdout:
            raise RuntimeError("Android BD-03 instrumentation failed")
    finally:
        try:
            if forwarded:
                adb("reverse", "--remove", forwarded)
        finally:
            server.terminate()
            try:
                server.wait(timeout=5)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait(timeout=5)


def main():
    """Receives only local paths and an explicit Android device serial."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--adb", default="adb")
    parser.add_argument("--serial", required=True)
    parser.add_argument("--sample-dir", type=Path, required=True)
    parser.add_argument("--sdk-aar", type=Path, required=True)
    parser.add_argument("--adapter-aar", type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="mp-android-bd03-") as stage:
        run_probe(args, Path(stage))


if __name__ == "__main__":
    main()
