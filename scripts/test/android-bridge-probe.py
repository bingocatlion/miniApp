#!/usr/bin/env python3
"""Run Android bridge or launch checks through real Dimina workers and a loopback fixture."""

import argparse
import json
import os
from pathlib import Path
import re
import select
import subprocess
import tempfile
import time
from uuid import uuid4
from urllib.parse import urlsplit
from xml.etree import ElementTree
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
    "catalog": f"{LAUNCH_TEST}#shouldCheckTheCompleteBridgeCatalog",
    "catalog-feature": f"{LAUNCH_TEST}#shouldRejectCompiledOutCatalogSurface",
    "launch": f"{LAUNCH_TEST}#shouldLaunchWithWorkerTicketAndHonorBothRefusals",
    "offline": f"{LAUNCH_TEST}#shouldRejectOfflineLaunchWithoutCachedDecision",
    "delisted": f"{LAUNCH_TEST}#shouldHonorPublishedDelistingOnlineAndOffline",
    "telemetry": f"{LAUNCH_TEST}#shouldReportPublishedAndroidLaunch",
}
PUBLISHED_RECEIPTS = {"delisted": android_delisted_receipt, "telemetry": android_telemetry_receipt}
CONNECTED_CATALOGS = {"catalog", "catalog-feature"}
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
    if scenario == "catalog":
        script = "on-launch-catalog.js"
    probe_dir = DEMO.parent if scenario == "catalog" else DEMO
    hook = (probe_dir / "bridge-probe" / script).read_bytes().strip()
    if scenario == "catalog":
        catalog = (ROOT / "sdk/tests/bridge-fixtures/catalog.json").read_bytes()
        hook = hook.replace(b"__BRIDGE_FIXTURE_CATALOG__", catalog)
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
    launch_app = new_fixture_app_id() if args.scenario in CONNECTED_CATALOGS | {"launch", "offline", "br03", "br06"} else None
    if args.scenario in PUBLISHED_RECEIPTS:
        assets.mkdir(parents=True)
    else:
        native_package, entry_path = make_probe_assets(args.sample_dir.resolve(), assets, launch_app, args.scenario)
    gradle_opts = ["--max-workers=2"]
    if args.scenario in CONNECTED_CATALOGS | {"br03"}:
        gradle_opts.append("--offline")
    if args.scenario == "br06":
        gradle_opts = ["--offline", "--max-workers=1", "-Pmp.demo.bridgePerf=true"]
    gradle = [
        str(DEMO / "gradlew"), *gradle_opts, f"-Pmp.demo.sampleDir={args.sample_dir.resolve()}",
        f"-Pmp.demo.sdkAar={args.sdk_aar.resolve()}",
        f"-Pmp.demo.bridgeAdapterAar={args.adapter_aar.resolve()}",
        f"-Pmp.demo.bridgeProbeAssets={assets}",
    ]

    def adb(*command, **options):
        """Keeps every device action on the requested serial."""
        return subprocess.run([args.adb, "-s", args.serial, *command], timeout=120, check=True, **options)

    if args.scenario not in CONNECTED_CATALOGS:
        subprocess.run([*gradle, ":app:assembleDebug", ":app:assembleDebugAndroidTest"], cwd=DEMO, check=True)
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
    if args.scenario in CONNECTED_CATALOGS:
        server_args.append("--bridge-catalog")
    if args.scenario == "catalog":
        server_args.extend(local_developer_tls(stage, assets))
    server = subprocess.Popen([
        "node", str(ROOT / "examples/host-demo/mock-dist/server.mjs"),
        "--native-package", str(native_package), "--web-assets", str(web), "--port", "0", *server_args,
    ], cwd=ROOT, stdout=subprocess.PIPE, text=True)
    try:
        if not select.select([server.stdout], [], [], 10)[0]:
            raise TimeoutError("Loopback distribution fixture did not start")
        announcement = server.stdout.readline().strip()
        tls = None
        if args.scenario == "catalog":
            endpoints = json.loads(announcement)
            announcement = endpoints["origin"]
            tls = urlsplit(endpoints["developerOrigin"])
            if tls.scheme != "https" or tls.hostname != "localhost" or tls.port is None:
                raise RuntimeError("Invalid loopback developer HTTPS endpoint")
        origin = urlsplit(announcement)
        if origin.scheme != "http" or origin.hostname != "127.0.0.1" or origin.port is None:
            raise RuntimeError("Invalid loopback distribution fixture address")
        if args.scenario in CONNECTED_CATALOGS:
            run_connected_catalog(args, gradle, adb, origin, launch_app, tls)
        else:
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


def local_developer_tls(stage, assets):
    """Creates a disposable root and a leaf for the loopback developer test endpoint."""
    root_key = stage / "catalog-ca.key"
    root_certificate = assets / "catalog-ca.pem"
    leaf_key = stage / "catalog-developer.key"
    leaf_request = stage / "catalog-developer.csr"
    leaf_certificate = stage / "catalog-developer.pem"
    extensions = stage / "catalog-developer.ext"
    extensions.write_text("subjectAltName=DNS:localhost\nbasicConstraints=critical,CA:FALSE\n")
    commands = [
        ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=Bridge catalog temporary CA",
         "-keyout", root_key, "-out", root_certificate, "-addext", "basicConstraints=critical,CA:TRUE"],
        ["req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=localhost",
         "-keyout", leaf_key, "-out", leaf_request],
        ["x509", "-req", "-in", leaf_request, "-CA", root_certificate, "-CAkey", root_key, "-set_serial", "1",
         "-days", "1", "-extfile", extensions, "-out", leaf_certificate],
    ]
    for command in commands:
        subprocess.run(["openssl", *command], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return ["--developer-key", str(leaf_key), "--developer-cert", str(leaf_certificate)]


def run_connected_catalog(args, gradle, adb, origin, app_id, tls=None):
    """Runs the real connected gate on the requested device and scoped reverse mapping."""
    relays = []
    try:
        for endpoint in (origin, tls):
            if endpoint is not None:
                relay = f"tcp:{endpoint.port}"
                adb("reverse", "--no-rebind", relay, relay)
                relays.append(relay)
        developer = [f"-Pandroid.testInstrumentationRunnerArguments.mp_catalog_tls_origin={tls.geturl()}"] if tls else []
        subprocess.run([
            *gradle,
            f"-Pandroid.injected.device.serial={args.serial}",
            f"-Pandroid.testInstrumentationRunnerArguments.class={ANDROID_TESTS[args.scenario]}",
            f"-Pandroid.testInstrumentationRunnerArguments.mp_bd03_origin={origin.geturl()}",
            f"-Pandroid.testInstrumentationRunnerArguments.mp_launch_app_id={app_id}",
            *developer, ":app:connectedCheck",
        ], cwd=DEMO, env={**os.environ, "ANDROID_SERIAL": args.serial}, check=True)
        verify_connected_catalog(args)
    finally:
        for relay in reversed(relays):
            adb("reverse", "--remove", relay)


def verify_connected_catalog(args):
    """Rejects successful Gradle exits with no matching executed test on the selected Android device."""
    reports = DEMO / "app/build/outputs/androidTest-results/connected/debug"
    expected_class, expected_method = ANDROID_TESTS[args.scenario].split("#")
    matched = []
    for report in reports.glob("TEST-*.xml"):
        for suite in ElementTree.parse(report).findall(".//testsuite"):
            devices = {prop.get("value") for prop in suite.findall("./properties/property[@name='device']")}
            if args.serial not in devices:
                continue
            matched.extend(test for test in suite.findall("testcase")
                           if test.get("classname") == expected_class and test.get("name") == expected_method)
    if len(matched) != 1 or any(matched[0].find(tag) is not None for tag in ("failure", "error", "skipped")):
        raise RuntimeError(f"Missing successful connectedCheck case {expected_method} for {args.serial}")
    print(f"Android connectedCheck verified {expected_method} on {args.serial}")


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
