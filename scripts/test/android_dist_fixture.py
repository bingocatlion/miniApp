"""Relay signed Android launch checks and package traffic to an isolated real backend."""

from contextlib import contextmanager
from hashlib import sha256
from http.client import HTTPException
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import re
import secrets
import socket
import subprocess
import sys
import threading
import time
from urllib.parse import urlsplit

IOS_FIXTURE = Path(__file__).resolve().parents[2] / "examples/host-demo/ios/BridgeUITests"
sys.path.insert(0, str(IOS_FIXTURE))
from run_rotation import (  # noqa: E402
    EVENTS, LAUNCH, REGISTER, SNAPSHOT_TTL_SECONDS, check_launch, exchange, fixture_sql, local_http,
    manifest_token, set_delisted,
)
sys.path.remove(str(IOS_FIXTURE))


def android_manifest_package(status, cache, raw, release):
    """Checks the Android release identity while the signed launch decision supplies its entry."""
    assert status == 200 and cache == "no-store", "manifest must be available and non-cacheable"
    body = json.loads(raw)
    data = body["data"]
    assert body["code"] == 0 and data["appId"] == release["app_id"], "manifest release identity mismatch"
    assert data["versionCode"] == release["version_code"], "manifest release version mismatch"
    assert data["sha256"] == release["sha256"], "manifest package digest mismatch"
    assert data["path"] == "", "the Android manifest should leave routing to the signed launch plan"
    return local_http(data["packageUrl"])


def android_event_counts(release):
    """Counts only processed inbox records and Android analytics for the seeded release."""
    app_id, version = release["app_id"], release["version_code"]
    assert re.fullmatch(r"mp_app_[0-9A-HJKMNP-TV-Z]{26}", app_id)
    assert type(version) is int and version > 0
    fields = json.dumps([{"app_id": app_id, "version_code": version, "type": "launch", "scene": "1001"}])
    result = fixture_sql(f"""SELECT
       (SELECT count(*) FROM mp_dist.sdk_event_inbox WHERE processed_at IS NOT NULL
        AND batch ->> 'os' = 'android' AND batch -> 'events' @> '{fields}'::jsonb),
       (SELECT count(*) FROM mp_analytics.analytics_outbox AS outbox
        JOIN mp_miniapp.miniapp AS app ON outbox.payload ->> 'app_id' = app.id::text
        WHERE app.app_id = '{app_id}' AND outbox.event = 'MiniAppLaunch'
          AND outbox.payload ->> 'version_code' = '{version}' AND outbox.payload ->> 'os' = 'android');""")
    return tuple(map(int, result.split("|")))


def check_android_event_batch(status, response, body, release):
    """Checks the server's actual signed batch and its single launch event."""
    result = json.loads(response)
    assert status == 200 and result["code"] == 0, "signed Android event batch failed"
    assert result["data"] == {"accepted": 1, "dropped": 0}, "expected one accepted event"
    batch = json.loads(body)
    assert batch["os"] == "android" and len(batch["events"]) == 1, "expected one actual Android event"
    event = batch["events"][0]
    assert (event["app_id"], event["version_code"], event["type"], event["scene"]) == (
        release["app_id"], release["version_code"], "launch", "1001",
    ), "Android startup telemetry differs from the seeded launch"


@contextmanager
def android_published_fixture(scenario):
    """Distributes one seed's credentials in memory and records only request counts."""
    dist = local_http(os.environ["MP_TEST_BR11_DIST_ORIGIN"])
    cdn = local_http(os.environ["MP_TEST_BR11_CDN_ORIGIN"])
    if dist.path or cdn.path or dist.query or cdn.query or dist.fragment or cdn.fragment:
        raise ValueError("Provide loopback distribution and CDN origins without paths")
    seed = json.loads(Path(os.environ["MP_TEST_BR11_SEED"]).read_text())
    release = seed["release"]
    telemetry = scenario == "telemetry"
    manifest_path = f"/v1/dist/apps/{release['app_id']}/manifest"
    config_path = "/" + secrets.token_urlsafe(24)
    state = {
        "configured": False, "delisted": False, "offline": False, "signed_registrations": 0,
        "launches": [], "manifest_requests": 0, "package_requests": 0, "offline_launch_attempts": 0,
        "reads_before_delisting": None,
        "package_target": None, "listing_restored": False, "errors": [], "event_batches": 0,
        "release": release, "event_baseline": android_event_counts(release) if telemetry else None,
    }

    class Relay(BaseHTTPRequestHandler):
        """Keeps the original backend request target, body and signing headers."""

        def log_message(self, _format, *args):
            """Suppress HTTP access logs that would include credentials."""

        def reply(self, status, cache, body, content_type="application/json"):
            """Returns one buffered local fixture response."""
            self.send_response(status)
            self.send_header("Cache-Control", cache or "no-store")
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            """Hands off credentials once, then relays the actual manifest and ZIP."""
            if self.path == config_path and not state["configured"]:
                state["configured"] = True
                body = {
                    "origin": origin, "hostKey": seed["host_key"], "hostSecret": seed["host_key_secret"],
                    "appId": release["app_id"], "appAlias": release["app_alias"],
                    "versionCode": release["version_code"],
                }
                self.reply(200, "no-store", json.dumps(body).encode())
                return
            self.handle_fixture_request()

        def do_POST(self):
            """Changes only the isolated fixture's listing or forwarding state."""
            self.handle_fixture_request()

        def handle_fixture_request(self):
            """Fails with a sanitized diagnostic when a local contract differs."""
            try:
                self.dispatch()
            except (AssertionError, KeyError, ValueError, OSError, HTTPException,
                    subprocess.SubprocessError) as error:
                state["errors"].append(str(error) if isinstance(error, AssertionError) else type(error).__name__)
                self.reply(502, "no-store", b"{}")

        def dispatch(self):
            """Counts the device's reads before forwarding, including denied requests."""
            if scenario == "delisted" and self.command == "POST" and self.path == config_path + "/delist":
                assert state["launches"] == [False] and state["package_requests"] == 1, "expected initial live launch"
                set_delisted(release, True)
                state["delisted"] = True
                state["reads_before_delisting"] = state["manifest_requests"], state["package_requests"]
                time.sleep(SNAPSHOT_TTL_SECONDS)
                self.reply(200, "no-store", b"")
                return
            if scenario == "delisted" and self.command == "POST" and self.path == config_path + "/offline":
                assert state["launches"] == [False, True], "offline requires actual server refusal"
                state["offline"] = True
                self.reply(200, "no-store", b"")
                return
            if self.command == "GET" and self.headers.get("Host") == cdn.netloc:
                state["package_requests"] += 1
                assert self.path == state["package_target"] and not state["delisted"], "unexpected package read"
                status, cache, data = exchange(cdn, "GET", self.path)
                assert status == 200 and sha256(data).hexdigest() == release["sha256"], "published ZIP mismatch"
                self.reply(status, cache, data, content_type="application/zip")
                return
            path = urlsplit(self.path).path
            if self.command == "GET" and path.startswith("/v1/dist/apps/") and path.endswith("/manifest"):
                state["manifest_requests"] += 1
                assert path == manifest_path, "manifest app ID differs from the canonical seed"
                assert not state["delisted"], "manifest was read after delisting"
                status, cache, data = exchange(dist, "GET", self.path)
                manifest_token(self.path)
                package = android_manifest_package(status, cache, data, release)
                assert package.netloc == cdn.netloc, "manifest did not point to the isolated CDN"
                state["package_target"] = package.path + (f"?{package.query}" if package.query else "")
                self.reply(status, cache, data)
                return
            if self.command == "POST" and (path in (REGISTER, LAUNCH) or telemetry and path == EVENTS):
                self.signed_distribution(path)
                return
            self.reply(404, "no-store", b"{}")

        def signed_distribution(self, path):
            """Relays CDN-independent SDK calls and checks the live server's decision."""
            if state["offline"]:
                assert path == LAUNCH, "offline retry unexpectedly registered the device again"
                state["offline_launch_attempts"] += 1
                self.close_connection = True
                self.connection.shutdown(socket.SHUT_RDWR)
                return
            body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
            headers = {name: value for name, value in self.headers.items()
                       if name.lower() not in {"connection", "host", "content-length", "accept-encoding"}}
            assert all(self.headers.get(key) for key in ("X-Host-Key", "X-Host-Sign", "X-Host-Ts")), "unsigned SDK request"
            status, cache, response = exchange(dist, "POST", self.path, headers, body)
            if path == REGISTER:
                assert json.loads(body)["platform"] == "android", "expected Android registration"
                assert status == 200 and json.loads(response)["code"] == 0, "signed registration failed"
                state["signed_registrations"] += 1
            elif path == LAUNCH:
                check_launch(status, response, state["delisted"], release["app_id"])
                if not state["delisted"]:
                    assert json.loads(response)["data"]["path"] == "pages/index", "unexpected signed Android entry"
                state["launches"].append(state["delisted"])
            else:
                check_android_event_batch(status, response, body, release)
                state["event_batches"] += 1
            self.reply(status, cache, response)

    with ThreadingHTTPServer(("127.0.0.1", 0), Relay) as server:
        origin = f"http://127.0.0.1:{server.server_port}"
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            yield origin, config_path, cdn.port, release["app_id"], state
        finally:
            server.shutdown()
            if state["delisted"]:
                set_delisted(release, False)
                state["listing_restored"] = True
            for error in state["errors"]:
                print(f"Android distribution relay: {error}", flush=True)


def android_delisted_receipt(state):
    """Reports verified live and disconnected distribution observations without credentials."""
    assert not state["errors"], "distribution relay encountered a contract failure"
    assert state["signed_registrations"] == 1 and state["launches"] == [False, True], "signed launch history differs"
    before_manifests, before_packages = state["reads_before_delisting"]
    assert before_manifests >= 1 and before_packages == 1, "expected a published manifest and one package download"
    denied_manifests = state["manifest_requests"] - before_manifests
    denied_packages = state["package_requests"] - before_packages
    assert denied_manifests == denied_packages == 0, "denied launch requested a published resource"
    assert state["offline_launch_attempts"] >= 1, "SDK did not attempt its disconnected transport"
    assert state["listing_restored"], "the fixture app listing was not restored"
    return {
        "signedRegistrations": state["signed_registrations"], "onlineLaunchStatus": 200, "delistedLaunchStatus": 200,
        "manifestRequests": state["manifest_requests"], "packageRequests": state["package_requests"],
        "deniedManifestRequests": denied_manifests, "deniedPackageRequests": denied_packages,
        "offlineLaunchAttempts": state["offline_launch_attempts"], "listingRestored": state["listing_restored"],
    }


def android_telemetry_receipt(state):
    """Matches the actual Android event batch with both durable PostgreSQL receipts."""
    assert not state["errors"], "distribution relay encountered a contract failure"
    assert state["signed_registrations"] == 1 and state["launches"] == [False], "expected one signed launch"
    assert state["manifest_requests"] >= 1 and state["package_requests"] == 1, "published package was not delivered"
    assert state["event_batches"] == 1, "expected one accepted signed Android launch batch"
    release = state["release"]
    assert android_event_counts(release) == tuple(value + 1 for value in state["event_baseline"]), "expected one inbox and outbox row"
    return {
        "signedRegistrations": 1, "onlineLaunchStatus": 200, "manifestRequests": state["manifest_requests"],
        "packageRequests": 1, "archiveSha256": release["sha256"], "entryPath": "pages/index", "manifestPath": "",
        "launchInfoVersion": release["version_code"], "eventBatches": 1, "accepted": 1, "dropped": 0,
        "sdkInboxRowsAdded": 1, "analyticsOutboxRowsAdded": 1,
    }
