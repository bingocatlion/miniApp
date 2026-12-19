#!/usr/bin/env python3
"""Drive the simulator demo UI as the right peer of the real native IM contract."""

import base64
import hashlib
import io
import json
import os
import plistlib
import queue
import secrets
import subprocess
import sys
import tempfile
import threading
from urllib.parse import parse_qs, unquote, urlsplit
from urllib.request import Request, urlopen
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


def raw_peer(probe, first):
    """Run the unaffected native test peer and forward its stdin transcript."""
    with subprocess.Popen([probe], stdin=subprocess.PIPE) as child:
        child.stdin.write(first)
        child.stdin.flush()
        for frame in sys.stdin.buffer:
            child.stdin.write(frame)
            child.stdin.flush()
            if json.loads(frame)["action"] == "unbind":
                break
        child.stdin.close()
        return child.wait()


def get_accounts(fixture):
    """Resolve two numeric IDs after signed SDK admission, scoped to the right host token."""
    token_hash = hashlib.sha256(fixture["host_user_token"].encode()).hexdigest()
    query = f"""
SELECT actor.im_user_id, counterpart.im_user_id
FROM mp_dist.host_session AS session
JOIN mp_im.user_map AS actor ON actor.mp_user_id = session.user_id AND actor.tenant_id = session.tenant_id
JOIN mp_im.user_map AS counterpart ON counterpart.tenant_id = actor.tenant_id
                                 AND counterpart.mp_user_id <> actor.mp_user_id
WHERE session.token_hash = decode('{token_hash}', 'hex');
""".encode()
    database = urlsplit(os.environ["DATABASE_URL"])
    params = parse_qs(database.query)
    connection_env = {
        "PGHOST": database.hostname or "localhost",
        "PGPORT": str(database.port or 5432),
        "PGDATABASE": unquote(database.path.lstrip("/")),
        "PGUSER": unquote(database.username or "postgres"),
        "PGPASSWORD": unquote(database.password or ""),
        "PGOPTIONS": params.get("options", [""])[0],
        "PGSSLMODE": params.get("sslmode", ["prefer"])[0],
    }
    result = subprocess.check_output(
        ["psql", "-XAt", "-F", ":"],
        env={**os.environ, **connection_env},
        input=query, stderr=subprocess.DEVNULL,
    )
    actor, opposite = map(int, result.strip().split(b":"))
    assert actor > 0 and opposite > 0 and actor != opposite
    return actor, opposite


def bootstrap_peer(probe, first):
    """Admit the real account once to discover its numeric identity before launching the UI."""
    with subprocess.Popen([probe], stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
        child.stdin.write(first)
        child.stdin.flush()
        for frame in child.stdout:
            if frame.startswith(b"SWIFT_IM_READY "):
                break
        else:
            raise RuntimeError("SDK admission did not complete")
        child.stdin.write(b'{"action":"unbind"}\n')
        child.stdin.flush()
        child.stdin.close()
        assert child.wait(timeout=5) == 0


def marker(event, payload=""):
    """Emit only the existing native contract framing expected by its server."""
    print(f"SWIFT_IM_{event} {payload}", flush=True)


def exchange(endpoint, route, value=None):
    """Exchange synthetic fixture frames with the local UI driver."""
    request = Request(f"{endpoint}/{route}", None if value is None else json.dumps(value).encode())
    with urlopen(request, timeout=40) as response:
        return response.read()


def inject_simulator_push(session_ref):
    """Deliver the host alert through the simulator's notification service."""
    payload = {"aps": {"alert": {"title": "New message"}}, "type": "im",
               "session_ref": session_ref, "unread": "5"}
    with tempfile.NamedTemporaryFile(suffix=".apns") as notification:
        notification.write(json.dumps(payload).encode())
        notification.flush()
        subprocess.run(
            ["xcrun", "simctl", "push", os.environ["MP_F7_IOS_SIMULATOR"],
             "co.mp.demo.host-im", notification.name],
            check=True, stdout=subprocess.DEVNULL,
        )


def right_peer(first, probe):
    """Pair the existing backend test's right actor with an already running XCTest."""
    fixture = json.loads(first)
    bootstrap_peer(probe, first)
    actor, peer = get_accounts(fixture)
    fixture["im_user_id"] = str(actor)
    fixture["device_id"] = "ffi-swift-im-probe"
    certificate = Path(os.environ["SSL_CERT_FILE"]).read_bytes()
    endpoint = os.environ["MP_HOST_IM_UI_FIXTURE"]
    exchange(endpoint, "register", {
        "fixture": fixture, "peer": str(peer),
        "certificate": base64.b64encode(certificate).decode(),
    })
    conversation = f"dm:{min(actor, peer)}:{max(actor, peer)}"

    def read_actions():
        """Forward existing backend fixture commands to the XCTest actor."""
        for frame in io.FileIO(0, "r", closefd=False):
            data = json.loads(frame)
            if data["action"] == "open-push":
                inject_simulator_push(data["session_ref"])
            exchange(endpoint, "action", data)
            if data["action"] == "unbind":
                return

    threading.Thread(target=read_actions, daemon=True).start()
    while True:
        event, body = json.loads(exchange(endpoint, "event"))
        if event == "ready":
            marker("READY")
        elif event == "received":
            marker("MESSAGE", json.dumps({
                "conversation": conversation, "seq": body["seq"], "text": body["text"],
            }))
        elif event == "sent":
            marker("SENT", str(body["seq"]))
        elif event == "push-backgrounded":
            marker("PUSH_BACKGROUNDED")
        elif event == "push-opened":
            marker("PUSH_OPENED", json.dumps(body["positions"]))
        elif event == "finished":
            return


def perf_host(first, endpoint):
    """Give the iOS performance test a signed host and return only its numeric receipt."""
    fixture = json.loads(first)
    fixture["device_id"] = "ffi-swift-sdk-perf"
    certificate = Path(os.environ["SSL_CERT_FILE"]).read_bytes()
    exchange(endpoint, "register", {"fixture": fixture, "certificate": base64.b64encode(certificate).decode()})
    event, receipt = json.loads(exchange(endpoint, "event"))
    if event != "performance":
        raise RuntimeError("missing iOS SDK performance receipt")
    print(f"IOS_SDK_PERF_RECEIPT {json.dumps(receipt)}", flush=True)


def run_ui_contract(with_android=False, sdk_perf=False, standalone_gateway=False, push=False):
    """Start the requested XCUITest before providing signed backend credentials."""
    database = urlsplit(os.environ["TEST_DATABASE_URL"])
    if database.hostname not in ("127.0.0.1", "localhost", "::1"):
        raise ValueError("iOS interface contract requires a loopback PostgreSQL URL")
    fixture = {}
    registered = threading.Event()
    armed = threading.Event()
    actions, events = queue.Queue(), queue.Queue()
    route_prefix = f"/{secrets.token_urlsafe(24)}/"

    class FixtureHandler(BaseHTTPRequestHandler):
        def log_message(self, _format, *args):
            """Keep even fixture route details out of HTTP access logs."""
            pass

        def respond(self, body=b""):
            """Respond with explicit no-store behavior for credential handoff."""
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            """Deliver queued events or fixture values to the appropriate local actor."""
            if not self.path.startswith(route_prefix):
                self.send_error(404)
                return
            route = self.path[len(route_prefix):]
            if route == "next":
                self.respond(json.dumps(actions.get(timeout=35)).encode())
            elif route == "event":
                self.respond(json.dumps(events.get(timeout=35)).encode())
            elif route in ("configuration", "certificate", "peer") and registered.wait(30):
                if route == "configuration":
                    self.respond(json.dumps(fixture["fixture"]).encode())
                elif route == "certificate":
                    self.respond(base64.b64decode(fixture["certificate"]))
                else:
                    self.respond(fixture["peer"].encode())
            else:
                self.send_error(404)

        def do_POST(self):
            """Queue input commands and collect native interface observations."""
            if not self.path.startswith(route_prefix):
                self.send_error(404)
                return
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            route = self.path[len(route_prefix):]
            if route == "armed":
                armed.set()
            elif route == "register":
                fixture.update(body)
                registered.set()
            elif route == "action":
                actions.put(body)
            elif route in ("ready", "received", "sent", "finished", "performance",
                           "push-backgrounded", "push-opened"):
                events.put((route, body))
            else:
                self.send_error(404)
                return
            self.respond()

    with ThreadingHTTPServer(("127.0.0.1", 0), FixtureHandler) as server:
        base = f"http://127.0.0.1:{server.server_port}{route_prefix[:-1]}"
        threading.Thread(target=server.serve_forever, daemon=True).start()
        original_run = Path(os.environ["MP_F7_IOS_XCTESTRUN"]).resolve()
        config = plistlib.loads(original_run.read_bytes())
        if "TestConfigurations" in config:
            test_targets = (target for item in config["TestConfigurations"] for target in item["TestTargets"])
        else:
            test_targets = (target for name, target in config.items() if not name.startswith("__"))
        fixture_env = "MP_HOST_SDK_PERF_FIXTURE" if sdk_perf else "MP_HOST_IM_UI_FIXTURE"
        for target in test_targets:
            target.setdefault("EnvironmentVariables", {})[fixture_env] = base
        test_class = "HostSdkPerformanceUITests" if sdk_perf else "BoundImUITests"
        with tempfile.NamedTemporaryFile(dir=original_run.parent, suffix=".xctestrun") as staged_run:
            # The runner plist holds only a loopback URL, and configuration stays in memory.
            plistlib.dump(config, staged_run)
            staged_run.flush()
            command = [
                "xcodebuild", "test-without-building", "-xctestrun", staged_run.name,
                "-destination", f"platform=iOS Simulator,id={os.environ['MP_F7_IOS_SIMULATOR']}",
                "-parallel-testing-enabled", "NO",
                f"-only-testing:MiniAppHostImNetworkUITests/{test_class}",
                "-resultBundlePath", os.environ["MP_F7_IOS_RESULT"],
            ]
            with open(os.environ["MP_F7_IOS_TEST_LOG"], "w", encoding="utf-8") as log:
                ui = subprocess.Popen(command, stdout=log, stderr=subprocess.STDOUT)
                try:
                    assert armed.wait(60), "XCUITest did not open the IM tab"
                    if sdk_perf:
                        case = "should_measure_ios_host_sdk_cold_start_and_store"
                        adapter = "MP_TEST_F6_IOS_SDK_PERF"
                    else:
                        if standalone_gateway:
                            case = "should_exchange_bound_android_and_ios_host_im_through_standalone_gateway"
                        elif with_android:
                            case = "should_exchange_bound_android_and_ios_host_im_over_wss"
                        else:
                            case = "should_reconnect_bound_swift_host_demo_im_over_wss"
                        adapter = "MP_TEST_F7_IM_SWIFT_DEMO"
                    backend_env = {**os.environ, fixture_env: base, adapter: str(Path(__file__).resolve())}
                    if push:
                        backend_env["MP_TEST_F7_IOS_PUSH_HARNESS"] = "1"
                    backend = subprocess.run(
                        [os.environ["MP_F7_IOS_BACKEND"], "--exact", case, "--ignored", "--nocapture"],
                        env=backend_env,
                        timeout=180, check=False,
                    )
                    assert backend.returncode == 0, "native fixture did not reach its receipt"
                    assert ui.wait(timeout=15) == 0, "XCUITest did not pass"
                finally:
                    if ui.poll() is None:
                        ui.terminate()
                        ui.wait(timeout=15)
        server.shutdown()
    return 0

def main():
    """Dispatch the two seeded peers using their separate fixture keys."""
    if sys.argv[1:] == ["--run"]:
        return run_ui_contract()
    if sys.argv[1:] == ["--run-with-push"]:
        return run_ui_contract(push=True)
    if sys.argv[1:] == ["--run-with-android"]:
        return run_ui_contract(with_android=True)
    if sys.argv[1:] == ["--run-with-android-standalone"]:
        return run_ui_contract(with_android=True, standalone_gateway=True)
    if sys.argv[1:] == ["--run-sdk-perf"]:
        return run_ui_contract(sdk_perf=True)
    first = sys.stdin.buffer.readline()
    if not first:
        raise RuntimeError("native test fixture missing")
    if endpoint := os.environ.get("MP_HOST_SDK_PERF_FIXTURE"):
        perf_host(first, endpoint)
        return 0
    probe = os.environ["MP_F7_IOS_NATIVE_PEER"]
    if json.loads(first)["noise_key"] == [0x7b] * 32:
        right_peer(first, probe)
        return 0
    return raw_peer(probe, first)


if __name__ == "__main__":
    sys.exit(main())
