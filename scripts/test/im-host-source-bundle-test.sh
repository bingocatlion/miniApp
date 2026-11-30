#!/usr/bin/env bash
# Check that the exported sources resolve and build outside the platform workspace.
set -euo pipefail

repo_root=$(cd "$(dirname "$0")/../.." && pwd)
fixture=$(mktemp -d "${TMPDIR:-/tmp}/im-host-source-test.XXXXXX")
trap 'rm -rf -- "$fixture"' EXIT
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$fixture/target}
python3 "$repo_root/scripts/package/export-im-host.py" "$fixture/host"
cd "$fixture/host"

test ! -e crates/mp-miniapp
test ! -e crates/mp-dist
test ! -e sdk
test "$(cat SOURCE_REVISION)" = "$(git -C "$repo_root" rev-parse HEAD)"
deps=$(cargo tree --locked -p mp-server --no-default-features --features diesel-backend,im \
    --edges normal,build --prefix none --format '{p}')
grep -Eq '^mp-im ' <<< "$deps"
grep -Eq '^diesel ' <<< "$deps"
if grep -Eq '^mp-(miniapp|dist|sdk)' <<< "$deps"; then
    echo 'exported IM host depends on a platform business or SDK package' >&2
    exit 1
fi
cargo build --locked -p mp-server -p mp-im -p mp-migrate --no-default-features \
    --features mp-server/diesel-backend,mp-server/im,mp-im/gateway-bin,mp-migrate/im \
    --bins --message-format=json-render-diagnostics > "$fixture/build.jsonl"
python3 - "$fixture/build.jsonl" <<'PY'
import json
import os
from pathlib import Path
import subprocess
import sys

artifacts = {}
for line in Path(sys.argv[1]).read_text().splitlines():
    event = json.loads(line)
    if event["reason"] == "compiler-artifact" and event.get("executable"):
        artifacts[event["target"]["name"]] = event
for binary in ("mp-server", "mp-im-gateway", "mp-migrate"):
    path = Path(artifacts[binary]["executable"])
    assert path.is_file() and os.access(path, os.X_OK), path

server = artifacts["mp-server"]
assert {"diesel-backend", "im"}.issubset(server["features"])
assert {"redis-cache", "miniapp-distribution"}.isdisjoint(server["features"])
assert {"gateway-bin", "redis-cache"}.issubset(artifacts["mp-im-gateway"]["features"])
routes = json.loads(subprocess.check_output([server["executable"], "routes", "--json"]))
ids = {route["id"] for route in routes}
assert {"dist.device.register", "oauth.im.credentials"}.issubset(ids)
assert {"dist.manifest.get", "dist.launch.check"}.isdisjoint(ids)
PY

cd "$fixture"
mv host relocated
cd relocated
cargo check --locked -p mp-migrate --features im
