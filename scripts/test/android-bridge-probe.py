#!/usr/bin/env python3
"""Run Android bridge or launch checks through real Dimina workers and a loopback fixture."""

import argparse
import json
from pathlib import Path
import re
import select
import subprocess
import tempfile
import time
from uuid import uuid4
from urllib.parse import urlsplit
from zipfile import ZIP_DEFLATED, ZipFile

from android_dist_fixture import android_delisted_receipt, android_published_fixture, android_telemetry_receipt


ROOT = Path(__file__).resolve().parents[2]
DEMO = ROOT / "examples/host-demo/android"
APP_A = "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ"
APP_B = "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZY"
LAUNCH_TEST = "co.mp.demo.android.HostLaunchTest"
ANDROID_TESTS = {
    "bd03": "co.mp.demo.android.HostBridgeAppIdTest",
    "br03": f"{LAUNCH_TEST}#shouldDeliverBridgeEventsToTheAdmittedDiminaWorker",
    "br06": "co.mp.demo.android.HostBridgePerfTest",
    "launch": f"{LAUNCH_TEST}#shouldLaunchWithWorkerTicketAndHonorBothRefusals",
    "offline": f"{LAUNCH_TEST}#shouldRejectOfflineLaunchWithoutCachedDecision",
    "delisted": f"{LAUNCH_TEST}#shouldHonorPublishedDelistingOnlineAndOffline",
    "telemetry": f"{LAUNCH_TEST}#shouldReportPublishedAndroidLaunch",
}
PUBLISHED_RECEIPTS = {"delisted": android_delisted_receipt, "telemetry": android_telemetry_receipt}
RUNNER = "co.mp.demo.android.test/androidx.test.runner.AndroidJUnitRunner"
LOG_ENTRY = re.compile(r"^\S+\s+\S+\s+(\d+)\s+\d+\s+([VDIWEFA])\s+([^:]+): (.*)$")
LAUNCH_CREDENTIAL = re.compile(r"mp(?:lt|mt)_[A-Za-z0-9_-]{43}(?![A-Za-z0-9_-])")


def new_fixture_app_id():
    """Allocates an independent canonical ULID so every launch run starts without a local package."""
    alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"
    value = uuid4().int
    return "mp_app_" + "".join(alphabet[(value >> (5 * index)) & 31] for index in reversed(range(26)))


def make_probe_assets(sample_dir, output, launch_app, scenario):
    """Repackage the archived sample with the selected test-only launch callback."""
    config = json.loads((sample_dir / "config.json").read_text())
    native_package = sample_dir / f"{config['appId']}.zip"
    script = "on-launch-check.js" if launch_app else "on-launch.js"
    if scenario == "br06":
        script = "on-launch-perf.js"
    if scenario == "br03":
        script = "on-launch-subscription.js"
    hook = (DEMO / "bridge-probe" / script).read_bytes().strip()
    if launch_app:
        hook = hook.replace(b"__LAUNCH_FIXTURE_APP__", launch_app.encode("ascii"))
    with ZipFile(native_package) as original:
        code = original.read("main/logic.js")
        launch, newline, remaining = code.partition(b"\n")
        if not newline or launch.count(b"onLaunch(){}") != 1:
            raise ValueError("The expected Dimina sample launch entry changed")
        code = launch.replace(b"onLaunch(){}", b"onLaunch:" + hook, 1) + newline + remaining
        if launch_app:
            output.mkdir(parents=True)
            package = output.parent / "launch.zip"
            write_probe_package(original, code, package)
            return package, config["path"]
        version = int(time.time())
        for app_id in (APP_A, APP_B):
            directory = output / "jsapp" / app_id
            directory.mkdir(parents=True)
            metadata = dict(config, appId=app_id, name="BD-03", versionCode=version, versionName="bd03")
            (directory / "config.json").write_text(json.dumps(metadata))
            write_probe_package(original, code, directory / f"{app_id}.zip")
    return native_package, config["path"]


def write_probe_package(original, code, output):
    """Copies the sample assets while replacing only the test worker callback."""
    with ZipFile(output, "w", compression=ZIP_DEFLATED) as probe:
        for name in original.namelist():
            probe.writestr(name, code if name == "main/logic.js" else original.read(name))


def check_launch_logs(logcat, marker, scenario):
    """Checks the current BR-08 process while keeping log payloads out of the receipt."""
    method = ANDROID_TESTS[scenario].split("#")[1]
    expected_launches = 2 if scenario == "launch" else 1
    records = [match.groups() for line in logcat.splitlines() if (match := LOG_ENTRY.match(line))]
    boundary = next((index for index in reversed(range(len(records)))
                     if records[index][2].strip() == "MpLaunchProbe" and records[index][3] == marker), None)
    if boundary is None:
        raise RuntimeError("Could not identify the marker for the current Android launch run")
    start = next((index for index in reversed(range(len(records)))
                  if index > boundary and records[index][2].strip() == "TestRunner"
                  and records[index][3].startswith(f"started: {method}(")), None)
    if start is None:
        raise RuntimeError("Could not identify the current Android launch log window")
    pid = records[start][0]
    session = []
    for process, level, tag, message in records[start + 1:]:
        if process != pid:
            continue
        if tag.strip() == "TestRunner" and message.startswith(f"finished: {method}("):
            break
        session.append((level, tag.strip(), message))
    else:
        raise RuntimeError("Could not find the end of the current Android launch log window")

    launches = sum(level == "D" and tag == "MpDiminaLaunch" and message == "Dimina resumed admitted app"
                   for level, tag, message in session)
    engine_debug = sum(level == "D" and tag == "QuickJSEngine" for level, tag, _ in session)
    exposed = sum(bool(LAUNCH_CREDENTIAL.search(message)) for _, _, message in session)
    print(f"ANDROID_LAUNCH_LOG_SCAN launches={launches} quickjs_debug_lines={engine_debug} credential_lines={exposed}")
    if launches != expected_launches or engine_debug == 0:
        raise RuntimeError("Android launch log scan did not observe the expected admissions and QuickJS debug logs")
    if exposed != 0:
        raise RuntimeError("Android Dimina launch logged a plaintext credential")


def run_probe(args, stage):
    """Builds probe-only APKs and starts the fixture on the explicitly chosen local device."""
    assets = stage / "assets"
    launch_app = new_fixture_app_id() if args.scenario in {"launch", "offline", "br03", "br06"} else None
    if args.scenario in PUBLISHED_RECEIPTS:
        assets.mkdir(parents=True)
    else:
        native_package, entry_path = make_probe_assets(args.sample_dir.resolve(), assets, launch_app, args.scenario)
    gradle_opts = ["--max-workers=2"]
    if args.scenario == "br03":
        gradle_opts.append("--offline")
    if args.scenario == "br06":
        gradle_opts = ["--offline", "--max-workers=1", "-Pmp.demo.bridgePerf=true"]
    subprocess.run([
        str(DEMO / "gradlew"), *gradle_opts, f"-Pmp.demo.sampleDir={args.sample_dir.resolve()}",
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
    if args.scenario in PUBLISHED_RECEIPTS:
        with android_published_fixture(args.scenario) as (origin, config_path, cdn_port, app_id, state):
            run_device_probe(adb, args.scenario, urlsplit(origin), app_id, config_path, cdn_port)
        print(json.dumps(PUBLISHED_RECEIPTS[args.scenario](state)))
        return

    web = stage / "web"
    (web / (launch_app or APP_A)).mkdir(parents=True)
    server_args = ["--app-id", launch_app, "--entry-path", entry_path] if launch_app else []
    server = subprocess.Popen([
        "node", str(ROOT / "examples/host-demo/mock-dist/server.mjs"),
        "--native-package", str(native_package), "--web-assets", str(web), "--port", "0", *server_args,
    ], cwd=ROOT, stdout=subprocess.PIPE, text=True)
    try:
        if not select.select([server.stdout], [], [], 10)[0]:
            raise TimeoutError("Loopback distribution fixture did not start")
        origin = urlsplit(server.stdout.readline().strip())
        if origin.scheme != "http" or origin.hostname != "127.0.0.1" or origin.port is None:
            raise RuntimeError("Invalid loopback distribution fixture address")
        run_device_probe(adb, args.scenario, origin, launch_app)
    finally:
        server.terminate()
        try:
            server.wait(timeout=5)
        except subprocess.TimeoutExpired:
            server.kill()
            server.wait(timeout=5)


def run_device_probe(adb, scenario, origin, launch_app, config_path=None, cdn_port=None):
    """Installs scoped loopback forwards and verifies one real instrumentation case."""
    forwarded = []
    relay_port = f"tcp:{origin.port}"
    try:
        for port in (origin.port, cdn_port):
            if port is not None:
                remote = f"tcp:{port}"
                adb("reverse", "--no-rebind", remote, relay_port)
                forwarded.append(remote)
        launch_args = ["-e", "mp_launch_app_id", launch_app] if launch_app else []
        if config_path is not None:
            launch_args.extend(["-e", "mp_dist_probe_config", origin.geturl() + config_path])
        if scenario == "launch" or scenario in PUBLISHED_RECEIPTS:
            adb("shell", "log", "-t", "MpLaunchProbe", launch_app)
        result = adb("shell", "am", "instrument", "-w", "-e", "class", ANDROID_TESTS[scenario],
                     "-e", "mp_bd03_origin", origin.geturl(), *launch_args, RUNNER, capture_output=True, text=True)
        print(result.stdout, end="")
        if "OK (1 test)" not in result.stdout:
            raise RuntimeError(f"Android worker scenario {scenario} failed")
        if scenario == "launch" or scenario in PUBLISHED_RECEIPTS:
            audit = adb("logcat", "-d", "-v", "threadtime", capture_output=True, encoding="utf-8", errors="replace")
            check_launch_logs(audit.stdout, launch_app, scenario)
    finally:
        removal_failure = None
        for remote in reversed(forwarded):
            try:
                adb("reverse", "--remove", remote)
            except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
                removal_failure = error
        if removal_failure is not None:
            raise removal_failure


def main():
    """Receives only local paths and an explicit Android device serial."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scenario", choices=ANDROID_TESTS, default="bd03")
    parser.add_argument("--adb", default="adb")
    parser.add_argument("--serial", required=True)
    parser.add_argument("--sample-dir", type=Path, required=True)
    parser.add_argument("--sdk-aar", type=Path, required=True)
    parser.add_argument("--adapter-aar", type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix=f"mp-android-{args.scenario}-") as stage:
        run_probe(args, Path(stage))


if __name__ == "__main__":
    main()
