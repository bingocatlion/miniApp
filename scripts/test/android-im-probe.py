#!/usr/bin/env python3
"""Connect the PostgreSQL/Wire2 test driver to the SDK inside an Android test APK."""

import argparse
from contextlib import ExitStack, contextmanager
import fcntl
import json
import os
from pathlib import Path
import re
import selectors
import socket
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit


TEST_APP = "co.mp.sdk.test"
P2P_SENDER_TEST_APP = "co.mp.demo.android.p2psender.test"
TEST_CLASS = "co.mp.sdk.AndroidImPlatformProbeTest"
IM_RUST_CASE = "should_reconnect_bound_android_im_over_wss"
STANDALONE_IM_RUST_CASE = "should_reconnect_bound_android_im_through_standalone_gateway"
P2P_RUST_CASE = "should_register_a_certified_p2p_endpoint_from_the_bound_sdk"
IOS_FIXTURE = Path(__file__).resolve().parents[2] / "examples/host-demo/ios/NetworkUITests/fixture.py"


def adb(*args, check=True):
    """Use the explicitly selected test device for every ADB operation."""
    command = [os.environ["MP_ANDROID_PROBE_ADB"], "-s", os.environ["MP_ANDROID_PROBE_SERIAL"], *args]
    result = subprocess.run(command, capture_output=True, text=True, timeout=30)
    if check and result.returncode:
        raise RuntimeError(f"ADB {args[0]} failed: {result.stderr.strip() or result.stdout.strip()}")
    return result.stdout.strip()


def reverse_ports(fixture):
    """Expose the two ephemeral host endpoints without replacing existing mappings."""
    endpoints = (
        (urlsplit(fixture["origin"]), "http"),
        (urlsplit(fixture["wire_endpoint"]), "wss"),
    )
    with open(os.environ["MP_ANDROID_PROBE_REVERSES"], "a+", encoding="ascii") as leases:
        fcntl.flock(leases, fcntl.LOCK_EX)
        leases.seek(0)
        installed = set(leases.read().splitlines())
        for url, scheme in endpoints:
            if url.scheme != scheme or url.hostname != "127.0.0.1" or url.port is None:
                raise ValueError("Android fixture endpoints must use explicit loopback ports")
            target = f"tcp:{url.port}"
            if target not in installed:
                adb("reverse", "--no-rebind", target, target)
                leases.write(target + "\n")
                leases.flush()
                installed.add(target)


def forward_host():
    """Transparently exchange the command stream for one Android SDK instance."""
    fixture = json.loads(sys.stdin.buffer.readline())
    sender_screen = fixture.pop("android_p2p_sender", False)
    if "MP_TEST_F7_ANDROID_PUSH_HARNESS" in os.environ:
        fixture["android_push_ui"] = True
    fixture["tls_certificate"] = Path(os.environ["SSL_CERT_FILE"]).read_text()
    reverse_ports(fixture)
    port_key = "MP_ANDROID_PROBE_SENDER_FORWARD" if sender_screen else "MP_ANDROID_PROBE_FORWARD"
    port = int(os.environ[port_key])
    with socket.create_connection(("127.0.0.1", port), timeout=5) as connection:
        connection.sendall(json.dumps(fixture).encode() + b"\n")
        with selectors.DefaultSelector() as streams:
            streams.register(connection, selectors.EVENT_READ)
            streams.register(sys.stdin, selectors.EVENT_READ)
            while True:
                for event, _ in streams.select():
                    if event.fileobj == connection:
                        frame = connection.recv(65536)
                        if not frame:
                            return
                        sys.stdout.buffer.write(frame)
                        sys.stdout.buffer.flush()
                    else:
                        frame = os.read(sys.stdin.fileno(), 65536)
                        if frame:
                            connection.sendall(frame)
                        else:
                            streams.unregister(sys.stdin)
                            connection.shutdown(socket.SHUT_WR)


def await_device_port(process, log, port_key):
    """Wait for the test app to publish its loopback control port."""
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        match = re.search(rf"^INSTRUMENTATION_STATUS: {port_key}=(\d+)$", log.read_text(), re.M)
        if match:
            return f"tcp:{int(match[1])}"
        if process.poll() is not None:
            break
        time.sleep(0.05)
    raise RuntimeError("Android test did not publish its control port")


@contextmanager
def instrument_app(args, root, test_app, test_class, port_key, instrumentation_args):
    """Lease a single APK's instrumentation process and its APK-specific control port."""
    runner = f"{test_app}/androidx.test.runner.AndroidJUnitRunner"
    log = root / f"{test_app}.log"
    with log.open("wb") as instrument_log:
        instrument = subprocess.Popen(
            [args.adb, "-s", args.serial, "shell", "am", "instrument", "-w", "-r",
             "-e", "class", test_class, *instrumentation_args, runner],
            stdout=instrument_log, stderr=subprocess.STDOUT,
        )
    forwarded = None
    try:
        forwarded = f"tcp:{adb('forward', 'tcp:0', await_device_port(instrument, log, port_key))}"
        yield forwarded.removeprefix("tcp:")
        if instrument.wait(timeout=15) != 0 or "OK (1 test)" not in log.read_text():
            raise RuntimeError(f"Android instrumentation did not finish successfully in {test_app}")
        name = f"{test_class} [{test_app}]" if test_app == P2P_SENDER_TEST_APP else test_class
        print(f"{name}: OK (1 test)")
    except Exception:
        print(log.read_text(), file=sys.stderr)
        raise
    finally:
        if instrument.poll() is None:
            adb("shell", "am", "force-stop", test_app, check=False)
            instrument.terminate()
            instrument.wait(timeout=10)
        if forwarded:
            adb("forward", "--remove", forwarded, check=False)


def run_device(args):
    """Install the APK, run the complete Rust contract, and remove its port mappings."""
    os.environ["MP_ANDROID_PROBE_ADB"] = args.adb
    os.environ["MP_ANDROID_PROBE_SERIAL"] = args.serial
    test_app = "co.mp.demo.android.test" if args.demo_app_apk else TEST_APP
    test_class = "co.mp.demo.android.HostImRuntimeTest" if args.demo_app_apk else TEST_CLASS
    port_key = "MP_ANDROID_IM_PROBE_PORT"
    rust_program = "MP_TEST_F6_IM_ANDROID"
    rust_case = STANDALONE_IM_RUST_CASE if args.standalone_gateway else IM_RUST_CASE
    if args.p2p or args.p2p_ui:
        test_class = "co.mp.demo.android.HostP2pRuntimeTest"
        port_key = "MP_ANDROID_P2P_PROBE_PORT"
        rust_program = "MP_TEST_F6_P2P_LISTENER"
        rust_case = P2P_RUST_CASE
    if args.sdk_perf:
        test_class = "co.mp.demo.android.HostSdkPerformanceTest"
        port_key = "MP_ANDROID_SDK_PERF_PORT"
        rust_program = "MP_TEST_F6_ANDROID_SDK_PERF"
        rust_case = "should_measure_android_host_sdk_cold_start_and_store"
    paired_p2p = args.p2p_sender_apk is not None
    if args.demo_app_apk:
        adb("install", "-r", str(args.demo_app_apk))
    adb("install", "-r", str(args.apk))
    if paired_p2p:
        adb("install", "-r", str(args.p2p_sender_app_apk))
        adb("install", "-r", str(args.p2p_sender_apk))
    actions = [str(args.test_binary.resolve()), "--exact", rust_case, "--include-ignored", "--nocapture"]
    instrumentation_args = []
    if args.with_ios_ui:
        ios_mode = "--run-with-android-standalone" if args.standalone_gateway else "--run-with-android"
        actions = [sys.executable, str(IOS_FIXTURE), ios_mode]
        instrumentation_args = ["-e", "mp.im.host_count", "1"]
    if args.push_peer:
        actions = [str(args.test_binary.resolve()), "--exact",
                   "should_exchange_bound_android_and_ios_host_im_over_wss", "--ignored", "--nocapture"]
        instrumentation_args = ["-e", "mp.im.host_count", "1"]
    if args.p2p_ui:
        instrumentation_args = ["-e", "mp.p2p.receiver_screen", "1"]
    if paired_p2p:
        instrumentation_args += ["-e", "mp.p2p.host_count", "2"]

    with tempfile.TemporaryDirectory(prefix="mp-android-host-probe-") as directory:
        root = Path(directory)
        reverses = root / "reverses"
        reverses.touch()
        try:
            with ExitStack() as instruments:
                forwarded = instruments.enter_context(
                    instrument_app(args, root, test_app, test_class, port_key, instrumentation_args),
                )
                env = {
                    **os.environ,
                    rust_program: str(Path(__file__).resolve()),
                    "MP_ANDROID_PROBE_FORWARD": forwarded,
                    "MP_ANDROID_PROBE_REVERSES": str(reverses),
                }
                if args.with_ios_ui:
                    env["MP_F7_IOS_BACKEND"] = str(args.test_binary.resolve())
                if args.push_peer:
                    env["MP_TEST_F7_ANDROID_PUSH_HARNESS"] = "1"
                    env["MP_TEST_F7_IM_SWIFT_DEMO"] = str(args.push_peer.resolve())
                if args.p2p or args.p2p_ui:
                    env["MP_TEST_F7_P2P_RECEIVER_SCREEN"] = "1" if args.p2p_ui else "0"
                    env["MP_TEST_F7_P2P_DUAL_SCREEN"] = "1" if paired_p2p else "0"
                if paired_p2p:
                    env["MP_ANDROID_PROBE_SENDER_FORWARD"] = instruments.enter_context(
                        instrument_app(
                            args, root, P2P_SENDER_TEST_APP, test_class, port_key,
                            ["-e", "mp.p2p.receiver_screen", "1", "-e", "mp.p2p.host_count", "1"],
                        ),
                    )
                subprocess.run(
                    actions, check=True, env=env, timeout=260 if args.with_ios_ui else 150,
                )
        finally:
            for target in reverses.read_text().splitlines():
                adb("reverse", "--remove", target, check=False)


def main():
    """Run as a host controller or, when started by Rust, as its stream adapter."""
    if "MP_ANDROID_PROBE_FORWARD" in os.environ:
        forward_host()
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--adb", default="adb")
    parser.add_argument("--serial", required=True)
    parser.add_argument("--apk", type=Path, required=True)
    parser.add_argument("--test-binary", type=Path, required=True)
    parser.add_argument("--demo-app-apk", type=Path, help="Verify the Android host demo screen instead of F6 SDK")
    parser.add_argument("--p2p-sender-app-apk", type=Path, help="Second P2P demo APK built with mp.demo.p2pSender")
    parser.add_argument("--p2p-sender-apk", type=Path, help="Instrumentation APK for the second P2P demo")
    parser.add_argument("--standalone-gateway", action="store_true", help="Run the Android IM contract against packaged Auth and IM")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--p2p", action="store_true", help="Run the opt-in native P2P host probe")
    mode.add_argument("--p2p-ui", action="store_true", help="Receive and confirm messages in the Android P2P demo screen")
    mode.add_argument("--with-ios-ui", action="store_true", help="Pair the Android demo screen with an iOS XCUITest host")
    mode.add_argument("--push-peer", type=Path, help="Run Android notification clicks with an independent Swift IM probe")
    mode.add_argument("--sdk-perf", action="store_true", help="Measure Android SDK cold build and main-thread Store calls")
    args = parser.parse_args()
    if (args.p2p or args.p2p_ui) and args.demo_app_apk is None:
        parser.error("--p2p and --p2p-ui require --demo-app-apk")
    if args.p2p_sender_app_apk or args.p2p_sender_apk:
        if not (args.p2p_ui and args.p2p_sender_app_apk and args.p2p_sender_apk):
            parser.error("Dual Android screens require --p2p-ui, --p2p-sender-app-apk and --p2p-sender-apk")
    if args.with_ios_ui and args.demo_app_apk is None:
        parser.error("--with-ios-ui requires --demo-app-apk")
    if args.push_peer and (not args.demo_app_apk or not args.push_peer.is_file() or not os.access(args.push_peer, os.X_OK)):
        parser.error("--push-peer requires an executable Swift probe and --demo-app-apk")
    if args.standalone_gateway:
        if args.p2p or args.p2p_ui or args.push_peer or args.sdk_perf:
            parser.error("--standalone-gateway is only supported by the IM probe and --with-ios-ui")
        for variable in ("MP_TEST_STANDALONE_AUTH_BIN", "MP_TEST_STANDALONE_GATEWAY_BIN"):
            executable = Path(os.environ.get(variable, ""))
            if not executable.is_absolute() or not executable.is_file() or not os.access(executable, os.X_OK):
                parser.error(f"--standalone-gateway requires an absolute executable path in {variable}")
    if args.sdk_perf and args.demo_app_apk is None:
        parser.error("--sdk-perf requires --demo-app-apk")
    run_device(args)


if __name__ == "__main__":
    main()
