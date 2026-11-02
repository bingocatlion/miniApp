#!/usr/bin/env bash
# mp-platform local database journey (f2 task 6.14, ops/cicd-and-migrations.md §6.1).
#
#   scripts/local/mp-db.sh up       # compose up --wait postgres → bootstrap-local → up (migrations + roles.sql + rls.sql) → grant-local-service → check
#   scripts/local/mp-db.sh status   # mp-migrate status
#   scripts/local/mp-db.sh check    # readiness as the service login (exit 0 only when ready, 3 when migrations are pending)
#   scripts/local/mp-db.sh reset    # drop mp_platform only, then up again
#   scripts/local/mp-db.sh down     # compose stop (data kept)
#
# Only the compose project MP_LOCAL_PROJECT (default mp-local, deploy/local/docker-compose.yml) is touched; the port
# comes from POSTGRES_PORT (127.0.0.1, default 25432). MP_DB_SKIP_COMPOSE=1 uses an already running loopback server
# instead (POSTGRES_PORT / POSTGRES_USER / POSTGRES_PASSWORD of a superuser; e.g. scripts/migrate/test-env.sh).
# MP_MIGRATION_SET=core,im builds mp-migrate with the im feature and runs both sets. Never prints URLs or passwords.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
COMPOSE=(docker compose -f "$ROOT/deploy/local/docker-compose.yml")
export MP_LOCAL_PROJECT="${MP_LOCAL_PROJECT:-mp-local}"
export AB_LOCAL_PROJECT="${MP_LOCAL_PROJECT}"   # project-name variable of deploy/local/docker-compose.yml
SET="${MP_MIGRATION_SET:-core}"
PG_PORT="${POSTGRES_PORT:-25432}"
PG_USER="${POSTGRES_USER:-agent_base}"
PG_PASSWORD="${POSTGRES_PASSWORD:-local_dev_only}"
export MP_MIGRATE_PASSWORD="${MP_MIGRATE_PASSWORD:-local_dev_only}"
export MP_MIGRATE_ADMIN_URL="postgres://${PG_USER}:${PG_PASSWORD}@127.0.0.1:${PG_PORT}/postgres?sslmode=disable"
export MP_MIGRATE_URL="postgres://mp_migrate_local:${MP_MIGRATE_PASSWORD}@127.0.0.1:${PG_PORT}/mp_platform?sslmode=disable"
SERVICE_URL="postgres://mp_service_local:${MP_MIGRATE_PASSWORD}@127.0.0.1:${PG_PORT}/mp_platform?sslmode=disable"

log() { printf '[mp-db %s] %s\n' "$MP_LOCAL_PROJECT" "$*"; }

mp_migrate() {
  local features=()
  [[ "$SET" == *im* ]] && features=(--features im)
  cargo build -q -p mp-migrate ${features[@]+"${features[@]}"} --manifest-path "$ROOT/Cargo.toml"
  "$ROOT/target/debug/mp-migrate" "$@"
}

compose_up() {
  if [[ "${MP_DB_SKIP_COMPOSE:-0}" == 1 ]]; then log "using the running server on 127.0.0.1:${PG_PORT}"; return; fi
  "${COMPOSE[@]}" up -d --wait postgres
}

journey() {
  mp_migrate bootstrap-local
  mp_migrate up --set "$SET"
  # roles.sql leaves login memberships to IaC; locally the service login joins every runtime role after up.
  mp_migrate grant-local-service
  mp_migrate check --url "$SERVICE_URL"
  log "ready"
}

case "${1:-}" in
  up) compose_up; journey ;;
  status) mp_migrate status ;;
  check) mp_migrate check --url "$SERVICE_URL" ;;
  reset) mp_migrate reset-local; journey ;;
  down) "${COMPOSE[@]}" stop ;;
  *) sed -n '2,8p' "$0"; exit 2 ;;
esac
