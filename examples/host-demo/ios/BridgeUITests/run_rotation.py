#!/usr/bin/env python3
"""Run the native BR-11 contract against disposable loopback mp-server and PostgreSQL."""

import argparse
import hashlib
import http.client
import json
import os
import secrets
import subprocess
import threading
import time
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qsl, urlsplit

from run_local import run_xctest


REGISTER = "/v1/dist/device:register"
ROTATE = "/v1/dist/manifest-token:rotate"
LAUNCH = "/v1/dist/launch:check"
DAY = 86400


def local_http(value):
    """Accept only explicit HTTP endpoints on this machine."""
    address = urlsplit(value)
    if address.scheme != "http" or address.netloc != f"127.0.0.1:{address.port}" or not address.port:
        raise ValueError("BR-11 requires a loopback HTTP endpoint with an explicit port")
    return address


def expire_in_six_days(token):
    """Move exactly the newly issued test token into the rotation window."""
    assert token.startswith("mpmt_"), "registration returned no manifest credential"
    digest = hashlib.sha256(token.encode()).hexdigest()
    socket_dir = Path(os.environ["MP_TEST_BR11_PG_SOCKET"])
    assert socket_dir.is_absolute() and socket_dir.is_dir(), "a local PostgreSQL socket is required"
    expiry = subprocess.check_output([
        os.environ["MP_TEST_BR11_PSQL"], "-XqAt", "-v", "ON_ERROR_STOP=1", "-h", str(socket_dir),
        "-p", os.environ["MP_TEST_BR11_PG_PORT"], "-U", "postgres", "-d", "mp_platform",
    ], input=f"""UPDATE mp_dist.manifest_token
       SET expires_at = now() + interval '6 days'
       WHERE token_hash = decode('{digest}', 'hex') AND revoked_at IS NULL
       RETURNING EXTRACT(EPOCH FROM expires_at);""", text=True, stderr=subprocess.DEVNULL)
    expiry = float(expiry)
    now = time.time()
    assert now + 5 * DAY < expiry <= now + 6 * DAY, "original credential must enter the six-day window"
    return datetime.fromtimestamp(expiry, timezone.utc).isoformat()


def exchange(endpoint, method, target, headers=None, body=None):
    """Forward the original request target and signing headers without following redirects."""
    connection = http.client.HTTPConnection(endpoint.hostname, endpoint.port, timeout=10)
    try:
        connection.request(method, target, body=body, headers=headers or {})
        with connection.getresponse() as response:
            return response.status, response.getheader("Cache-Control"), response.read()
    finally:
        connection.close()


def manifest_token(target):
    """Verify the URL has exactly the two allowed public parameters."""
    pairs = parse_qsl(urlsplit(target).query, keep_blank_values=True)
    assert sorted(key for key, _ in pairs) == ["lang", "mt"], "manifest query has unexpected keys"
    return dict(pairs)["mt"], dict(pairs)["lang"]


def check_manifest(status, cache, raw, release):
    """Verify a wire response points to the same seeded release and local package."""
    assert status == 200 and cache == "no-store", "manifest must be available and non-cacheable"
    body = json.loads(raw)
    data = body["data"]
    assert body["code"] == 0 and data["path"], "iOS manifest requires an entry path"
    assert data["appId"] == release["app_id"], "manifest app differs from the canonical release"
    assert data["versionCode"] == release["version_code"], "manifest release version changed"
    assert data["sha256"] == release["sha256"], "manifest package digest changed"
    assert local_http(data["packageUrl"]).path, "manifest package must stay on loopback"


def run(args):
    """Age a real credential, observe the native traffic, then replay both exact URLs."""
    upstream = local_http(os.environ["MP_TEST_BR11_DIST_ORIGIN"])
    assert not (upstream.path or upstream.query or upstream.fragment), "set a distribution origin"
    seed = json.loads(Path(os.environ["MP_TEST_BR11_SEED"]).read_text())
    release = seed["release"]
    config_path = "/" + secrets.token_urlsafe(24)
    manifest_path = f"/v1/dist/apps/{release['app_id']}/manifest"
    state = {"registers": 0, "rotations": 0, "manifests": [], "errors": []}

    class Relay(BaseHTTPRequestHandler):
        def log_message(self, _format, *args):
            """Allow neither capability paths nor tokens into access logs."""
            pass

        def reply(self, status, cache, body):
            """Keep local credentials and manifests non-cacheable."""
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            if cache:
                self.send_header("Cache-Control", cache)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            """Deliver the one-time in-memory configuration or forward an exact manifest GET."""
            if self.path == config_path and not state.get("configuration_delivered"):
                state["configuration_delivered"] = True
                config = {
                    "origin": origin, "hostKey": seed["host_key"], "hostSecret": seed["host_key_secret"],
                    "appId": release["app_id"], "appAlias": release["app_alias"],
                }
                self.reply(200, "no-store", json.dumps(config).encode())
            elif self.path == config_path + "/observed":
                self.reply(200 if len(state["manifests"]) >= 2 else 204, "no-store", b"")
            else:
                self.forward()

        def do_POST(self):
            """Forward signed SDK control requests to the real distribution endpoint."""
            self.forward()

        def forward(self):
            """Inject the six-day fixture only at registration and at the first rotation."""
            path = urlsplit(self.path).path
            routes = {"GET": {manifest_path}, "POST": {REGISTER, ROTATE, LAUNCH}}
            if path not in routes[self.command]:
                self.reply(404, "no-store", b"{}")
                return
            try:
                size = int(self.headers.get("Content-Length", "0"))
                body = self.rfile.read(size) if size else None
                headers = {k: v for k, v in self.headers.items() if k.lower() not in {
                    "connection", "host", "content-length", "accept-encoding",
                }}
                if path == ROTATE:
                    state["rotations"] += 1
                    assert self.headers.get("x-device-sign"), "SDK rotation omitted the device signature"
                    if state["rotations"] == 1:
                        self.reply(503, "no-store", b'{"code":1003,"message":"fixture unavailable"}')
                        return
                status, cache, response = exchange(upstream, self.command, self.path, headers, body)
                if path == REGISTER:
                    state["registers"] += 1
                    registration = json.loads(response)
                    assert status == 200 and registration["code"] == 0, "device registration failed"
                    assert json.loads(body)["platform"] == "ios", "expected native iOS registration"
                    state["original"] = registration["data"]["manifest_token"]
                    registration["data"]["manifest_token_expires_at"] = expire_in_six_days(state["original"])
                    response = json.dumps(registration).encode()
                elif path == ROTATE:
                    rotation = json.loads(response)
                    assert status == 200 and rotation["code"] == 0 and cache == "no-store", "signed rotation failed"
                    state["replacement"] = rotation["data"]["manifest_token"]
                    expiry = datetime.fromisoformat(rotation["data"]["expires_at"].replace("Z", "+00:00"))
                    assert expiry.timestamp() > time.time() + 29 * DAY, "replacement needs a fresh expiry"
                elif path == manifest_path:
                    manifest_token(self.path)
                    check_manifest(status, cache, response, release)
                    state["manifests"].append(self.path)
                self.reply(status, cache, response)
            except (AssertionError, KeyError, ValueError, OSError, http.client.HTTPException,
                    subprocess.SubprocessError) as error:
                reason = str(error) if isinstance(error, AssertionError) else type(error).__name__
                state["errors"].append(f"{self.command} {path}: {reason}")
                self.reply(502, "no-store", b"{}")

    with ThreadingHTTPServer(("127.0.0.1", 0), Relay) as server:
        origin = f"http://127.0.0.1:{server.server_port}"
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            run_xctest(args, {"MP_HOST_ROTATION_FIXTURE": origin + config_path}, "MiniAppHostBridgeUITests/RotationTests")
            assert state["registers"] == 1 and state["rotations"] == 2, "expected one registration and two rotation attempts"
            assert len(state["manifests"]) == 2, "Dimina did not fetch both manifest URLs"
            old_target, new_target = state["manifests"]
            old_token, old_lang = manifest_token(old_target)
            new_token, new_lang = manifest_token(new_target)
            assert old_lang == new_lang and old_token != new_token, "rotation must replace only the credential"
            assert old_token == state["original"] and new_token == state["replacement"], "Dimina did not use the issued credentials"
            for target in (old_target, new_target):
                check_manifest(*exchange(local_http(origin), "GET", target), release)
            assert not state["errors"], "distribution relay encountered a contract failure"
        finally:
            server.shutdown()
            for error in state["errors"]:
                print("BR-11 relay", error, flush=True)

    print(json.dumps({
        "registrationCount": 1, "rotationCount": 2, "initialRotation": 503, "signedRotation": 200,
        "expiryDays": 6, "oldManifestAfterRotation": 200, "newManifestAfterRotation": 200,
        "renderedBeforeAndAfter": True, "queryKeys": ["lang", "mt"], "versionCode": release["version_code"],
    }))


def main():
    """Select prepared, signed XCTest artifacts and an isolated simulator."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--xctestrun", type=Path, required=True)
    parser.add_argument("--simulator", required=True)
    parser.add_argument("--result", type=Path, required=True)
    run(parser.parse_args())


if __name__ == "__main__":
    main()
