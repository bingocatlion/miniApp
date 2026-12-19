#!/usr/bin/env python3
"""Run the real P2P contract against two iOS demo apps on one local simulator."""

import base64
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import plistlib
import queue
import secrets
import subprocess
import sys
import tempfile
import threading
import time
from urllib.error import HTTPError
from urllib.parse import urlsplit

from fixture import exchange


ROLES = ("sender", "receiver")
FIXTURE_ENV = "MP_HOST_P2P_UI_FIXTURE"
RUST_CASE = "should_register_a_certified_p2p_endpoint_from_the_bound_sdk"


def bridge_peer(first):
    """Forward one signed account's commands and return observations made by XCTest."""
    profile = json.loads(first)
    role = profile.pop("ios_p2p_role")
    if role not in ROLES:
        raise ValueError("invalid P2P fixture role")
    profile["device_id"] = f"ffi-ios-p2p-{role}"
    endpoint = f"{os.environ[FIXTURE_ENV]}/{role}"
    certificate = Path(os.environ["SSL_CERT_FILE"]).read_bytes()
    exchange(endpoint, "register", {
        "configuration": profile, "certificate": base64.b64encode(certificate).decode(),
    })

    def send_commands():
        """Keep processing commands while the native test reads the preceding receipt."""
        for frame in sys.stdin.buffer:
            command = json.loads(frame)
            exchange(endpoint, "action", command)
            if command["action"] == "unbind":
                return

    threading.Thread(target=send_commands, daemon=True).start()
    while True:
        try:
            event, value = json.loads(exchange(endpoint, "event"))
        except HTTPError as error:
            if error.code == 504:
                continue
            raise
        if event == "FINISHED":
            return
        print(f"BOUND_P2P_{event} {value}", flush=True)


def make_handler(prefix, armed, commands):
    """Share account configuration and typed UI observations over one private loopback URL."""
    profiles = {}
    replies = {role: queue.Queue() for role in ROLES}

    class Handler(BaseHTTPRequestHandler):
        """No access logging or credential caching for fixture requests."""

        def log_message(self, _format, *args):
            """Keep transient routes and requests out of HTTP logs."""
            pass

        def respond(self, body=b""):
            """Return an uncached fixture response."""
            self.send_response(200)
            self.send_header("Cache-Control", "no-store")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def route(self):
            """Resolve requests below the per-run secret route prefix."""
            return self.path[len(prefix):].split("/") if self.path.startswith(prefix) else []

        def do_GET(self):
            """Return a pending command, a UI observation, or signed fixture configuration."""
            route = self.route()
            try:
                if route == ["next"]:
                    self.respond(json.dumps(commands.get(timeout=35)).encode())
                    return
                if len(route) == 2 and route[0] in ROLES:
                    role, name = route
                    if name == "event":
                        self.respond(json.dumps(replies[role].get(timeout=35)).encode())
                        return
                    if name == "certificate" and role in profiles:
                        self.respond(base64.b64decode(profiles[role][name]))
                        return
                    if name == "configuration" and role in profiles:
                        self.respond(json.dumps(profiles[role][name]).encode())
                        return
            except queue.Empty:
                self.send_error(504)
                return
            self.send_error(404)

        def do_POST(self):
            """Publish startup status, a peer command, or a UI observation."""
            route = self.route()
            size = int(self.headers.get("Content-Length", "0"))
            if not 0 < size <= 32768:
                self.send_error(400)
                return
            body = json.loads(self.rfile.read(size))
            if route == ["armed"]:
                armed.set()
                self.respond()
                return
            if len(route) != 2 or route[0] not in ROLES or route[1] not in ("register", "action", "event"):
                self.send_error(404)
                return
            role, name = route
            if name == "register":
                profiles[role] = body
                commands.put({"role": role, "action": "bind"})
            elif name == "action":
                commands.put({**body, "role": role})
            else:
                replies[role].put((body["name"], body.get("value", "")))
            self.respond()

    return Handler


def run_ui():
    """Start XCTest and the PostgreSQL contract on the explicitly selected local simulator."""
    database = urlsplit(os.environ["TEST_DATABASE_URL"])
    if database.hostname not in ("127.0.0.1", "localhost", "::1"):
        raise ValueError("iOS P2P interface contract requires loopback PostgreSQL")
    simulator = os.environ["MP_F7_IOS_SIMULATOR"]
    subprocess.run(["xcrun", "simctl", "install", simulator, os.environ["MP_F7_IOS_P2P_SENDER_APP"]], check=True)
    armed = threading.Event()
    commands = queue.Queue()
    prefix = f"/{secrets.token_urlsafe(24)}/"
    with ThreadingHTTPServer(("127.0.0.1", 0), make_handler(prefix, armed, commands)) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        endpoint = f"http://127.0.0.1:{server.server_port}{prefix[:-1]}"
        original = Path(os.environ["MP_F7_IOS_XCTESTRUN"]).resolve()
        config = plistlib.loads(original.read_bytes())
        if "TestConfigurations" in config:
            targets = (target for item in config["TestConfigurations"] for target in item["TestTargets"])
        else:
            targets = (target for name, target in config.items() if not name.startswith("__"))
        for target in targets:
            target.setdefault("EnvironmentVariables", {})[FIXTURE_ENV] = endpoint
        with tempfile.NamedTemporaryFile(dir=original.parent, suffix=".xctestrun") as staged:
            plistlib.dump(config, staged)
            staged.flush()
            run_contract(simulator, staged.name, endpoint, armed, commands)
        server.shutdown()
    return 0


def run_contract(simulator, xctestrun, endpoint, armed, commands):
    """Watch both children and preserve their local test logs on failure."""
    with open(os.environ["MP_F7_IOS_TEST_LOG"], "w", encoding="utf-8") as log:
        ui = subprocess.Popen([
            "xcodebuild", "test-without-building", "-xctestrun", xctestrun,
            "-destination", f"platform=iOS Simulator,id={simulator}", "-parallel-testing-enabled", "NO",
            "-only-testing:MiniAppHostImNetworkUITests/BoundP2pUITests",
            "-resultBundlePath", os.environ["MP_F7_IOS_RESULT"],
        ], stdout=log, stderr=subprocess.STDOUT)
        backend = None
        try:
            deadline = time.monotonic() + 75
            while not armed.wait(0.25):
                if time.monotonic() > deadline or ui.poll() is not None:
                    raise RuntimeError("iOS P2P XCTest did not start the command loop")
            backend = subprocess.Popen([
                os.environ["MP_F7_IOS_BACKEND"], "--exact", RUST_CASE, "--nocapture",
            ], env={
                **os.environ, FIXTURE_ENV: endpoint, "MP_TEST_F7_IOS_P2P_DUAL_SCREEN": "1",
                "MP_TEST_F6_P2P_LISTENER": str(Path(__file__).resolve()),
            })
            deadline = time.monotonic() + 175
            while backend.poll() is None:
                if ui.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError("iOS P2P XCTest ended before the backend receipt")
                time.sleep(0.2)
            if backend.returncode != 0:
                raise RuntimeError("iOS P2P backend contract failed")
            commands.put({"action": "finish"})
            if ui.wait(timeout=25) != 0:
                raise RuntimeError("iOS P2P XCTest failed")
        finally:
            for child in (backend, ui):
                if child is not None and child.poll() is None:
                    child.terminate()
                    child.wait(timeout=15)


if __name__ == "__main__":
    if sys.argv[1:] == ["--run"]:
        sys.exit(run_ui())
    bridge_peer(sys.stdin.buffer.readline())
