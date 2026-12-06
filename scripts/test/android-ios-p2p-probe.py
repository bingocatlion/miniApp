#!/usr/bin/env python3
"""Run the native P2P contract across two simulators on the local machine."""

import argparse
import base64
from contextlib import ExitStack
import importlib.util
import json
import os
from pathlib import Path
import re
import select
import selectors
import socket
import subprocess
import sys
import tempfile
from urllib.parse import urlsplit
from uuid import uuid4

SCRIPT = Path(__file__).resolve()
ANDROID_APP = "co.mp.demo.android.p2psender"
LISTENER = b"BOUND_P2P_LISTENER "
CROSS_RECEIPT = "BOUND_ANDROID_IOS_P2P_PASS direct_messages=2 bytes_each=1024 queued=1 acknowledged=1"
adapter_spec = importlib.util.spec_from_file_location("android_probe", SCRIPT.with_name("android-im-probe.py"))
android = importlib.util.module_from_spec(adapter_spec)
adapter_spec.loader.exec_module(android)


def endpoint_port(report):
    """Reads only the loopback port from the SDK's signed device registration."""
    identity = json.loads(report.removeprefix(LISTENER))
    endpoint = identity["endpoint_id"] if isinstance(identity, dict) else identity
    if not isinstance(endpoint, str) or not re.fullmatch(r"[a-zA-Z0-9]{52,64}", endpoint):
        raise ValueError("malformed fixture endpoint ID")
    database = os.environ["DATABASE_URL"]
    if urlsplit(database).hostname != "127.0.0.1":
        raise ValueError("P2P fixture requires loopback PostgreSQL")
    ticket = subprocess.check_output(
        ["psql", "-XAt", "-v", "ON_ERROR_STOP=1", "-v", f"endpoint={endpoint}", database],
        input="SELECT endpoint_ticket FROM ab_im.p2p_peers WHERE endpoint_id = :'endpoint';\n",
        text=True, timeout=5,
    ).strip()
    prefix = "mp-iroh-v1:"
    if not ticket.startswith(prefix):
        raise ValueError("registered SDK endpoint ticket is missing")
    payload = ticket[len(prefix):]
    addrs = json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4)))["addrs"]
    if len(addrs) != 1:
        raise ValueError("P2P requires an isolated loopback SDK build")
    match = re.fullmatch(r"127\.0\.0\.1:(\d+)", addrs[0].get("Ip", ""))
    if not match or not 0 < int(match[1]) <= 65535:
        raise ValueError("P2P requires an isolated loopback SDK build")
    return int(match[1])


def record_lease(name, value):
    """Lets the parent clean up even if Rust terminates a probe process."""
    path = Path(os.environ["MP_P2P_FIXTURE_DIRECTORY"]) / name
    with path.open("a", encoding="ascii") as ledger:
        ledger.write(f"{value}\n")


def stop_process(process):
    """Reaps only the process started for the current probe."""
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=5)


def start_udp(target, report, leases):
    """Routes one registered endpoint without modifying the device certificate or ticket."""
    port = endpoint_port(report)
    command = [os.environ["MP_ANDROID_PROBE_ADB"], "-s", os.environ["MP_ANDROID_PROBE_SERIAL"], "shell", "exec",
               os.environ["MP_P2P_GUEST_TOOL"], target, str(port)]
    with_pipe = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, text=True)
    leases.callback(stop_process, with_pipe)
    if not select.select([with_pipe.stdout], [], [], 5)[0]:
        raise TimeoutError("Android UDP bridge startup")
    pid, guest_port = map(int, with_pipe.stdout.readline().split())
    record_lease("guest-pids", pid)
    leases.callback(android.adb, "shell", "kill", str(pid), check=False)
    if target == "android":
        reply = android.adb("emu", "redir", "add", f"udp:{port}:{guest_port}")
        if reply != "OK":
            raise RuntimeError(f"Android UDP redirection failed: {reply}")
        record_lease("udp-ports", port)
        leases.callback(android.adb, "emu", "redir", "del", f"udp:{port}", check=False)
        listener = subprocess.check_output(["lsof", "-nP", f"-iUDP:{port}"], text=True)
        if f"UDP 127.0.0.1:{port}" not in listener or f"UDP *:{port}" in listener:
            raise RuntimeError("emulator UDP redirection must use host loopback")
    print(f"MP_P2P_LOOPBACK_UDP_READY {target}", file=sys.stderr, flush=True)


def forward_lines(target, read, write, source, profile):
    """Bridges command frames and leases the UDP route before reporting listener readiness."""
    write(json.dumps(profile).encode() + b"\n")
    lines = b""
    with ExitStack() as leases, selectors.DefaultSelector() as streams:
        streams.register(source, selectors.EVENT_READ)
        streams.register(sys.stdin, selectors.EVENT_READ)
        while True:
            events = streams.select(timeout=45)
            if not events:
                raise TimeoutError(f"no commands or receipts from the {target} fixture")
            for event, _ in events:
                if event.fileobj == source:
                    payload = read()
                    if not payload:
                        return
                    lines += payload
                    while b"\n" in lines:
                        line, _, lines = lines.partition(b"\n")
                        if line.startswith(LISTENER):
                            start_udp(target, line, leases)
                        sys.stdout.buffer.write(line + b"\n")
                    sys.stdout.buffer.flush()
                else:
                    payload = os.read(sys.stdin.fileno(), 65536)
                    if not payload:
                        raise RuntimeError("P2P fixture driver closed its command stream")
                    write(payload)


def run_peer():
    """Starts exactly one simulator's existing native SDK fixture for this account."""
    profile = json.loads(sys.stdin.buffer.readline())
    target = profile.pop("cross_simulator_target")
    if target == "android":
        profile["tls_certificate"] = Path(os.environ["SSL_CERT_FILE"]).read_text()
        android.reverse_ports(profile)
        with socket.create_connection(("127.0.0.1", int(os.environ["MP_P2P_ANDROID_PROBE_PORT"])), timeout=5) as wire:
            wire.settimeout(None)
            forward_lines(target, lambda: wire.recv(65536), wire.sendall, wire, profile)
    elif target == "ios":
        env = {**os.environ, "SIMCTL_CHILD_SSL_CERT_FILE": os.environ["SSL_CERT_FILE"]}
        process = subprocess.Popen(
            ["xcrun", "simctl", "spawn", os.environ["MP_P2P_IOS_SIMULATOR"], os.environ["MP_P2P_IOS_PROBE"]],
            env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, bufsize=0,
        )
        try:
            forward_lines(target, lambda: os.read(process.stdout.fileno(), 65536),
                          process.stdin.write, process.stdout, profile)
            if process.wait(timeout=5):
                raise RuntimeError("iOS P2P probe failed")
        finally:
            stop_process(process)
    else:
        raise ValueError("unknown P2P simulator fixture target")


def cleanup(root, tool, installed_apps):
    """Restores the simulator mappings and removes only artifacts leased by this run."""
    for port in (root / "udp-ports").read_text().splitlines():
        if f"udp:{port} " in android.adb("emu", "redir", "list"):
            android.adb("emu", "redir", "del", f"udp:{port}", check=False)
    for pid in (root / "guest-pids").read_text().splitlines():
        if tool in android.adb("shell", "cat", f"/proc/{pid}/cmdline", check=False):
            android.adb("shell", "kill", pid, check=False)
    for port in (root / "reverses").read_text().splitlines():
        android.adb("reverse", "--remove", port, check=False)
    android.adb("shell", "rm", "-f", tool, check=False)
    for app in reversed(installed_apps):
        android.adb("uninstall", app)


def run(args, root):
    """Executes the actual PostgreSQL/Wire2 contract and collects both mobile receipts."""
    os.environ.update(MP_ANDROID_PROBE_ADB=args.adb, MP_ANDROID_PROBE_SERIAL=args.serial)
    for key in ("DATABASE_URL", "TEST_DATABASE_URL"):
        if urlsplit(os.environ.get(key, "")).hostname != "127.0.0.1":
            raise ValueError("run the contract with the isolated local Docker test environment")
    if not re.fullmatch(r"emulator-\d+", args.serial):
        raise ValueError("use an Android Studio emulator serial")
    packages = (ANDROID_APP, ANDROID_APP + ".test")
    for app, apk in zip(packages, (args.app_apk, args.test_apk)):
        manifest = subprocess.check_output([str(args.aapt), "dump", "badging", str(apk)], text=True, timeout=15)
        if not manifest.startswith(f"package: name='{app}' "):
            raise ValueError(f"expected an isolated {app} APK")
    installed = android.adb("shell", "pm", "list", "packages").splitlines()
    if any(f"package:{app}" in installed for app in packages):
        raise ValueError("the isolated Android P2P test packages are already installed")
    for name in ("reverses", "guest-pids", "udp-ports"):
        (root / name).touch()
    tool = "/data/local/tmp/mp-p2p-udp-" + uuid4().hex
    installed_by_run = []
    try:
        bridge = root / "p2p-udp"
        subprocess.run(
            [str(args.ndk_cc), "-O2", "-Wall", "-Wextra", "-Werror",
             str(SCRIPT.parent / "fixtures/p2p-emulator-udp.c"), "-o", str(bridge)],
            check=True,
        )
        android.adb("push", str(bridge), tool)
        android.adb("shell", "chmod", "700", tool)
        for app, apk in zip(packages, (args.app_apk, args.test_apk)):
            android.adb("install", str(apk))
            installed_by_run.append(app)
        with android.instrument_app(
            args, root, packages[1], "co.mp.demo.android.HostP2pRuntimeTest",
            "MP_ANDROID_P2P_PROBE_PORT", ["-e", "mp.p2p.receiver_screen", "1", "-e", "mp.p2p.host_count", "2"],
        ) as port:
            env = {
                **os.environ,
                "MP_TEST_F6_P2P_LISTENER": str(SCRIPT),
                "MP_TEST_F7_P2P_RECEIVER_SCREEN": "1",
                "MP_TEST_F7_P2P_CROSS_SIMULATORS": "1",
                "MP_ANDROID_PROBE_REVERSES": str(root / "reverses"),
                "MP_P2P_FIXTURE_DIRECTORY": str(root),
                "MP_P2P_ANDROID_PROBE_PORT": port,
                "MP_P2P_IOS_SIMULATOR": args.ios_simulator,
                "MP_P2P_IOS_PROBE": str(args.ios_probe.resolve()),
                "MP_P2P_GUEST_TOOL": tool,
            }
            result = subprocess.run(
                [str(args.test_binary.resolve()), "--exact", android.P2P_RUST_CASE, "--nocapture"],
                env=env, timeout=180, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
            )
            print(result.stdout, end="", flush=True)
            result.check_returncode()
            if CROSS_RECEIPT not in result.stdout.splitlines():
                raise RuntimeError("missing bidirectional P2P and mailbox receipt")
    finally:
        cleanup(root, tool, installed_by_run)


def main():
    """Parses local fixture inputs or handles a peer launched by the Rust test."""
    if "MP_P2P_ANDROID_PROBE_PORT" in os.environ:
        run_peer()
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--adb", default="adb")
    parser.add_argument("--serial", required=True)
    parser.add_argument("--ios-simulator", required=True)
    for arg in ("app-apk", "test-apk", "test-binary", "ios-probe", "ndk-cc", "aapt"):
        parser.add_argument(f"--{arg}", type=Path, required=True)
    with tempfile.TemporaryDirectory(prefix="mp-p2p-cross-simulator-") as directory:
        run(parser.parse_args(), Path(directory))


if __name__ == "__main__":
    main()
