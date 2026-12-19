#!/usr/bin/env bash
# Check the exported build and optionally run the standalone and ScyllaDB process contracts.
set -euo pipefail

runtime=false
scylla_runtime=false
case "$#:${1-}" in
    0:) ;;
    1:--runtime|1:--runtime-scylla)
        runtime=true
        : "${MP_TEST_REDIS_URL:?runtime checks require an isolated Redis URL}"
        if [[ -z ${DATABASE_URL:-${TEST_DATABASE_URL:-}} ]]; then
            echo 'runtime checks require an isolated PostgreSQL URL that can create test databases' >&2
            exit 2
        fi
        if [[ "$1" == --runtime-scylla ]]; then
            scylla_runtime=true
            : "${MP_TEST_NATS_URL:?--runtime-scylla requires isolated NATS JetStream}"
            : "${SCYLLA_CONTACT_POINTS:?--runtime-scylla requires isolated ScyllaDB contact points}"
            : "${SCYLLA_KEYSPACE:?--runtime-scylla requires a test keyspace initialized with the shipped CQL}"
        fi
        ;;
    *) echo 'usage: im-host-source-bundle-test.sh [--runtime|--runtime-scylla]' >&2; exit 2 ;;
esac

repo_root=$(cd "$(dirname "$0")/../.." && pwd)
python3 "$repo_root/scripts/test/migration-embedding-relocation-test.py"
fixture=$(mktemp -d "${TMPDIR:-/tmp}/im-host-source-test.XXXXXX")
trap 'rm -rf -- "$fixture"' EXIT
if [[ -n ${CARGO_TARGET_DIR:-} && "$CARGO_TARGET_DIR" != /* ]]; then
    export CARGO_TARGET_DIR="$PWD/$CARGO_TARGET_DIR"
fi
checkout_target=${CARGO_TARGET_DIR:-$repo_root/target}
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$fixture/target}
python3 "$repo_root/scripts/package/export-im-host.py" "$fixture/host"
cd "$fixture/host"

test ! -e crates/mp-miniapp
test ! -e crates/mp-dist
test ! -e sdk
if grep -Eq '^zip = ' crates/mp-server/Cargo.toml; then
    echo 'exported IM host retains the miniapp seed ZIP dependency' >&2
    exit 1
fi
source_revision=$(cat SOURCE_REVISION)
test "$source_revision" = "$(git -C "$repo_root" rev-parse HEAD)"
for path in deploy/staging/im/Dockerfile deploy/staging/im/Dockerfile.dockerignore; do
    if [[ ! -f "$path" ]]; then
        printf 'exported IM host is missing the gateway image build input %s\n' "$path" >&2
        exit 1
    fi
    git -C "$repo_root" show "$source_revision:$path" | cmp - "$path"
done
sh scripts/migrate/scylla-migrations.sh crates/mp-server/scylla/migrations crates/mp-im/scylla/migrations >/dev/null
scylla_migrations=$(git -C "$repo_root" ls-tree -r --name-only "$source_revision" \
    -- crates/mp-server/scylla/migrations crates/mp-im/scylla/migrations)
while IFS= read -r path; do
    if [[ ! -f "$path" ]]; then
        printf 'exported IM host is missing CQL file %s\n' "$path" >&2
        exit 1
    fi
done <<< "$scylla_migrations"
deps=$(cargo tree --locked -p mp-server --no-default-features --features diesel-backend,im \
    --edges normal,build --prefix none --format '{p}')
grep -Eq '^mp-im ' <<< "$deps"
grep -Eq '^diesel ' <<< "$deps"
if grep -Eq '^mp-(miniapp|dist|sdk)' <<< "$deps"; then
    echo 'exported IM host depends on a platform business or SDK package' >&2
    exit 1
fi
gateway_deps=$(cargo tree --locked -p mp-im --no-default-features --features gateway-bin \
    --edges normal,build --prefix none --format '{p}')
if grep -Eq '^mp-(server|miniapp|dist|sdk)' <<< "$gateway_deps"; then
    echo 'exported standalone image requires the compatibility host or a platform business package' >&2
    exit 1
fi
cargo build --locked -p mp-server -p mp-im -p mp-migrate --no-default-features \
    --features mp-server/diesel-backend,mp-server/im,mp-im/gateway-bin,mp-migrate/im \
    --bins --message-format=json-render-diagnostics > "$fixture/build.jsonl"
python3 - "$fixture/build.jsonl" "$fixture/runtime-bin" "$runtime" <<'PY'
import json
import os
import shutil
from pathlib import Path
import subprocess
import sys

artifacts = {}
for line in Path(sys.argv[1]).read_text().splitlines():
    event = json.loads(line)
    if event["reason"] == "compiler-artifact" and event.get("executable"):
        artifacts[event["target"]["name"]] = event
runtime_dir = Path(sys.argv[2]) if sys.argv[3] == "true" else None
if runtime_dir is not None:
    runtime_dir.mkdir()
for binary in ("mp-server", "mp-im-gateway", "mp-migrate"):
    path = Path(artifacts[binary]["executable"])
    assert path.is_file() and os.access(path, os.X_OK), path
    if runtime_dir is not None:
        # Building the checkout's client fixtures may replace Cargo's binary paths.
        shutil.copy2(path, runtime_dir / binary)

server = artifacts["mp-server"]
assert {"diesel-backend", "im"}.issubset(server["features"])
assert {"redis-cache", "miniapp-distribution", "miniapp-sdk-oauth"}.isdisjoint(server["features"])
assert {"gateway-bin", "redis-cache"}.issubset(artifacts["mp-im-gateway"]["features"])
routes = json.loads(subprocess.check_output([server["executable"], "routes", "--json"]))
ids = {route["id"] for route in routes}
assert {"dist.device.register", "oauth.im.credentials"}.issubset(ids)
assert {"dist.manifest.get", "dist.launch.check", "dist.manifest_token.rotate", "dist.events.batch", "oauth.authorize", "oauth.token.device"}.isdisjoint(ids), ids
PY

cd "$fixture"
mv host relocated
cd relocated
cargo check --locked -p mp-migrate --features im
if [[ "$scylla_runtime" == false ]]; then
    cargo check --locked -p mp-server --no-default-features \
        --features diesel-backend,im,scylla-backend,redis-cache,mq-nats --bin mp-server
fi

if [[ "$runtime" == true ]]; then
    # The checkout fixture issues SDK grants. The exported Auth only exchanges IM credentials.
    test_features=diesel-backend,im,redis-cache,mq-nats,miniapp-sdk-oauth
    if [[ "$scylla_runtime" == true ]]; then
        cargo build --locked -p mp-server --no-default-features \
            --features diesel-backend,im,scylla-backend,redis-cache,mq-nats --bin mp-server \
            --message-format=json-render-diagnostics > "$fixture/scylla-build.jsonl"
        python3 - "$fixture/scylla-build.jsonl" "$fixture/runtime-bin/mp-server-scylla" <<'PY'
import json
from pathlib import Path
import shutil
import subprocess
import sys

records = (json.loads(line) for line in Path(sys.argv[1]).read_text().splitlines())
[host] = [record for record in records
          if record["reason"] == "compiler-artifact" and record.get("executable")
          and record["target"]["name"] == "mp-server"]
assert {"scylla-backend", "redis-cache", "mq-nats"}.issubset(host["features"])
assert {"miniapp-distribution", "miniapp-sdk-oauth"}.isdisjoint(host["features"])
routes = json.loads(subprocess.check_output([host["executable"], "routes", "--json"]))
ids = {route["id"] for route in routes}
assert {"dist.device.register", "oauth.im.credentials"}.issubset(ids), ids
assert {"dist.manifest.get", "dist.launch.check", "dist.manifest_token.rotate", "dist.events.batch", "oauth.authorize", "oauth.token.device"}.isdisjoint(ids), ids
shutil.copy2(host["executable"], sys.argv[2])
PY
        test_features+=,scylla-backend
    fi
    export MP_TEST_STANDALONE_AUTH_SOURCE_DIR="$PWD/crates/mp-server"
    export MP_TEST_STANDALONE_AUTH_BIN="$fixture/runtime-bin/mp-server"
    export MP_TEST_STANDALONE_GATEWAY_BIN="$fixture/runtime-bin/mp-im-gateway"
    export MP_TEST_MIGRATE_BIN="$fixture/runtime-bin/mp-migrate"
    export CARGO_TARGET_DIR="$checkout_target"
    cd "$repo_root"
    cargo test --locked -p mp-server --no-default-features --features "$test_features" --no-run \
        --test im_platform_device_id_postgres_test --message-format=json-render-diagnostics > "$fixture/test-build.jsonl"
    test_binary=$(python3 - "$fixture/test-build.jsonl" <<'PY'
import json
from pathlib import Path
import sys

records = (json.loads(line) for line in Path(sys.argv[1]).read_text().splitlines())
binaries = [record["executable"] for record in records
            if record["reason"] == "compiler-artifact" and record.get("executable")
            and record["target"]["name"] == "im_platform_device_id_postgres_test"]
assert len(binaries) == 1, binaries
print(binaries[0])
PY
    )
    run_runtime_case() {
        local name=$1 receipt=$2
        shift 2
        "$test_binary" "$name" --exact --nocapture --test-threads=1 "$@" | tee "$fixture/runtime-result.log"
        grep -Fq "$receipt" "$fixture/runtime-result.log"
    }
    run_runtime_case \
        standalone_process::standalone_delivery::should_deliver_and_catch_up_with_separate_auth_and_gateway_processes \
        STANDALONE_AUTH_REDIS_WSS_DELIVERY_PASS --ignored
    run_runtime_case \
        standalone_process::standalone_delivery::should_finish_offline_push_when_the_gateway_stops \
        STANDALONE_OFFLINE_PUSH_DRAIN_PASS --ignored
    run_runtime_case \
        standalone_process::standalone_delivery::should_finish_offline_push_with_external_endpoint_broker \
        STANDALONE_OFFLINE_PUSH_DRAIN_PASS --ignored
    run_runtime_case \
        standalone_process::standalone_delivery::should_recover_offline_intents_after_a_gateway_crashes \
        'STANDALONE_OFFLINE_INTENT_RECOVERY_PASS expired=5 settled=300' --ignored
    run_runtime_case \
        standalone_process::standalone_delivery::should_retry_only_unsettled_offline_push_endpoints \
        'STANDALONE_OFFLINE_ENDPOINT_SETTLEMENT_PASS fcm=1 harmony=2' --ignored
    run_runtime_case \
        standalone_process::standalone_delivery::readiness::should_report_not_ready_when_gateway_database_permissions_are_lost \
        'STANDALONE_DATABASE_READINESS_PASS permission_loss=2 recovered=2' --ignored
    run_runtime_case \
        standalone_process::standalone_delivery::readiness::should_export_push_credential_metrics_from_the_standalone_process \
        'STANDALONE_PUSH_METRICS_PASS providers=3' --ignored
    run_runtime_case \
        standalone_process::standalone_delivery::readiness::should_refuse_new_websockets_while_draining \
        'STANDALONE_SHUTDOWN_READINESS_PASS readiness=503 upgrade=503 existing_pong=1' --ignored
    run_runtime_case \
        should_issue_im_credentials_when_device_session_bound::case_1_device_session \
        STANDALONE_PLATFORM_WSS_PROCESS_PASS
    run_runtime_case \
        should_complete_g4_im_gate_for_two_bound_hosts \
        '"gatewayMode":"packaged"'
    if [[ "$scylla_runtime" == true ]]; then
        MP_TEST_PACKAGED_SCYLLA_BIN="$fixture/runtime-bin/mp-server-scylla" run_runtime_case \
            should_deliver_and_resume_bound_im_with_scylla_repositories \
            '"gatewayMode":"packaged-scylla"'
    fi
fi
