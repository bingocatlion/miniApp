#!/usr/bin/env bash
# P0 smoke (backend-copy-plan.md §10): the real mp-server binary on throwaway PostgreSQL / Redis / MinIO, connected
# as the local service login like a developer machine, answers /api/v1/health/ready (ready; db, migrations and
# storage ok) and serves /metrics.
#   scripts/migrate/test-env.sh run -- scripts/test/p0-smoke.sh
# Runs only inside test-env (needs its DATABASE_URL / REDIS_URL / MP_TEST_S3_*); never touches another server.
set -euo pipefail

: "${DATABASE_URL:?run under scripts/migrate/test-env.sh run}"
: "${REDIS_URL:?run under scripts/migrate/test-env.sh run}"
: "${MP_TEST_S3_ENDPOINT:?run under scripts/migrate/test-env.sh run}"

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
export MP_MIGRATE_PASSWORD="p0_smoke_only"
admin_url="${DATABASE_URL%/*}/postgres"
hostport="${DATABASE_URL#*@}"; hostport="${hostport%%/*}"
migrator_url="postgres://mp_migrate_local:${MP_MIGRATE_PASSWORD}@${hostport}/mp_platform?sslmode=disable"
service_url="postgres://mp_service_local:${MP_MIGRATE_PASSWORD}@${hostport}/mp_platform?sslmode=disable"

log() { printf '[p0-smoke] %s\n' "$*"; }

cargo build -q -p mp-migrate -p mp-server --manifest-path "$ROOT/Cargo.toml"
migrate="$ROOT/target/debug/mp-migrate"
"$migrate" bootstrap-local --admin-url "$admin_url"
"$migrate" up --url "$migrator_url" --set core
"$migrate" grant-local-service --admin-url "$admin_url"
"$migrate" check --url "$service_url"

port="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')"
work="$(mktemp -d)"
# The server writes logs/ next to its config dir; remove it afterwards unless it was already there.
logs_dir="$ROOT/crates/mp-server/logs"
[[ -e "$logs_dir" ]] && keep_logs=1 || keep_logs=0
cleanup() {
  kill "${pid:-0}" 2>/dev/null || true
  rm -rf "$work"
  [[ "$keep_logs" == 1 ]] || rm -rf "$logs_dir"
}
trap cleanup EXIT
# Storage goes through APP__FILESYSTEM__* (later layer than config/{default,development,local}.toml).
log "starting mp-server on 127.0.0.1:${port} as mp_service_local"
(
  cd "$ROOT/crates/mp-server"
  DATABASE_URL="$service_url" REDIS_URL="$REDIS_URL" \
    APP__FILESYSTEM__STORAGE_MODE=direct_s3 APP__FILESYSTEM__S3__ENDPOINT="$MP_TEST_S3_ENDPOINT" \
    APP__FILESYSTEM__S3__ACCESS_KEY="$MP_TEST_S3_ACCESS_KEY" APP__FILESYSTEM__S3__SECRET_KEY="$MP_TEST_S3_SECRET_KEY" \
    APP__FILESYSTEM__S3__REGION=us-east-1 JWT_SECRET="p0-smoke-$(date +%s)-not-a-real-secret-32b" \
    SERVER_HOST=127.0.0.1 SERVER_PORT="$port" MP_ROLE=all RUN_MODE=development \
    exec "$ROOT/target/debug/mp-server"
) >"$work/server.log" 2>&1 &
pid=$!

ready=""
for _ in $(seq 1 60); do
  if ! kill -0 "$pid" 2>/dev/null; then
    log "mp-server exited early:"; tail -40 "$work/server.log"; exit 1
  fi
  if ready="$(curl -fsS "http://127.0.0.1:${port}/api/v1/health/ready" 2>/dev/null)"; then break; fi
  sleep 1
done
if [[ -z "$ready" ]]; then
  log "/api/v1/health/ready never answered 200:"
  curl -sS "http://127.0.0.1:${port}/api/v1/health/ready" || true; echo
  tail -40 "$work/server.log"; exit 1
fi
log "ready: ${ready}"
# Overall ready, and db / migrations / storage ok. Audit follows the run-mode config (development leaves it off,
# reported disabled); redis has no real probe until f4. Their states are printed for the receipt.
printf '%s' "$ready" | python3 -c '
import json, sys
body = json.load(sys.stdin)
checks = body["checks"]
bad = [n for n in ("db", "migrations", "storage") if checks.get(n, {}).get("status") != "ok"]
bad += [] if body.get("status") == "ready" else ["status"]
print("[p0-smoke] probes:", ", ".join("%s=%s" % (n, c.get("status")) for n, c in sorted(checks.items())))
sys.exit(1 if bad else 0)
' || { log "blocking probe not ok"; exit 1; }
metrics="$(curl -fsS "http://127.0.0.1:${port}/metrics")"
log "/metrics: $(printf '%s\n' "$metrics" | grep -c '^# TYPE') metric families"
log "ok"
