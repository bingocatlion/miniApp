#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
PROJECT_NAME="${PROJECT_NAME:-uakweb-legacy-app-zero-postgres}"
POSTGRES_IMAGE="${POSTGRES_IMAGE:-postgres:16-alpine}"
POSTGRES_CONTAINER="${PROJECT_NAME}-db"
POSTGRES_DATA_DIR_HOST="${POSTGRES_DATA_DIR_HOST:-${REPO_ROOT}/.tmp/docker-postgres/${PROJECT_NAME}}"
POSTGRES_USER="${POSTGRES_USER:-uakweb}"
POSTGRES_PASSWORD="${POSTGRES_PASSWORD:-uakweb123}"
POSTGRES_DB="${POSTGRES_DB:-uakweb}"
TARGET_APP_ID="${LEGACY_APP_ZERO_TARGET_APP_ID:-4242}"
MIGRATION_PATH="${REPO_ROOT}/backend/scripts/migrations/postgres_promote_legacy_app_zero_messages_dialogs.sql"

if [[ "${TARGET_APP_ID}" == "0" ]]; then
  echo "LEGACY_APP_ZERO_TARGET_APP_ID must be non-zero" >&2
  exit 2
fi

if ! docker ps >/dev/null 2>&1; then
  echo "Docker daemon is not available. Start Docker Desktop or the Docker daemon, then re-run:" >&2
  echo "  bash backend/scripts/legacy-app-zero-postgres-migration-smoke.sh" >&2
  exit 1
fi

if ! docker image inspect "${POSTGRES_IMAGE}" >/dev/null 2>&1; then
  echo "PostgreSQL image is not available locally: ${POSTGRES_IMAGE}" >&2
  echo "Pull it first, then re-run this script. Example:" >&2
  echo "  docker pull ${POSTGRES_IMAGE}" >&2
  exit 1
fi

cleanup() {
  docker rm -f "${POSTGRES_CONTAINER}" >/dev/null 2>&1 || true
  rm -rf "${POSTGRES_DATA_DIR_HOST}" >/dev/null 2>&1 || true
}
trap cleanup EXIT

docker rm -f "${POSTGRES_CONTAINER}" >/dev/null 2>&1 || true
rm -rf "${POSTGRES_DATA_DIR_HOST}"
mkdir -p "${POSTGRES_DATA_DIR_HOST}"
docker run -d \
  --name "${POSTGRES_CONTAINER}" \
  -v "${POSTGRES_DATA_DIR_HOST}:/var/lib/postgresql/data" \
  -e POSTGRES_USER="${POSTGRES_USER}" \
  -e POSTGRES_PASSWORD="${POSTGRES_PASSWORD}" \
  -e POSTGRES_DB="${POSTGRES_DB}" \
  "${POSTGRES_IMAGE}" >/dev/null

echo "Waiting for PostgreSQL readiness..."
postgres_ready=0
for _ in $(seq 1 60); do
  if docker exec "${POSTGRES_CONTAINER}" pg_isready \
    -U "${POSTGRES_USER}" \
    -d "${POSTGRES_DB}" >/dev/null 2>&1; then
    postgres_ready=1
    break
  fi
  sleep 1
done

if [[ "${postgres_ready}" != "1" ]]; then
  echo "PostgreSQL did not become available in time." >&2
  docker logs "${POSTGRES_CONTAINER}" || true
  exit 1
fi

docker exec -i "${POSTGRES_CONTAINER}" psql \
  -v ON_ERROR_STOP=1 \
  -U "${POSTGRES_USER}" \
  -d "${POSTGRES_DB}" <<'SQL'
CREATE TABLE protocol_messages (
    id TEXT PRIMARY KEY NOT NULL,
    message_type TEXT NOT NULL,
    target_type TEXT NOT NULL,
    target_id TEXT NULL,
    content TEXT NOT NULL,
    metadata JSONB NULL,
    protocol_message_id INTEGER NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    app_id BIGINT NOT NULL DEFAULT 0,
    sender_protocol_user_id BIGINT NOT NULL DEFAULT 0
);
CREATE INDEX idx_protocol_messages_app_protocol_message_id
    ON protocol_messages(app_id, protocol_message_id);

CREATE TABLE dialogs (
    app_id BIGINT NOT NULL DEFAULT 0,
    owner_user_id BIGINT NULL,
    peer_type TEXT NOT NULL,
    peer_id BIGINT NOT NULL,
    top_message BIGINT NOT NULL DEFAULT 0,
    read_inbox_max BIGINT NOT NULL DEFAULT 0,
    unread_count INTEGER NOT NULL DEFAULT 0,
    pts BIGINT NOT NULL DEFAULT 0,
    folder_id INTEGER NOT NULL DEFAULT 0,
    pinned_order INTEGER NULL,
    notify_settings JSONB NULL,
    notify_settings_from BIGINT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    deleted_at TIMESTAMPTZ NULL
);
CREATE UNIQUE INDEX uq_dialogs_owner_identity
    ON dialogs(app_id, COALESCE(owner_user_id, 0), peer_type, peer_id)
    WHERE deleted_at IS NULL;

INSERT INTO protocol_messages (
    id, message_type, target_type, target_id, content, metadata,
    protocol_message_id, app_id, sender_protocol_user_id
) VALUES
    ('legacy-message', 'text', 'chat', '701', '{}', '{}', 101, 0, 11),
    ('scoped-message', 'text', 'chat', '701', '{}', '{}', 202, 77, 22);

INSERT INTO dialogs (
    app_id, owner_user_id, peer_type, peer_id, top_message,
    read_inbox_max, unread_count, pts, folder_id
) VALUES
    (0, 11, 'user', 22, 101, 0, 1, 101, 0),
    (77, 33, 'user', 44, 202, 0, 2, 202, 0);
SQL

docker exec -i "${POSTGRES_CONTAINER}" psql \
  -v ON_ERROR_STOP=1 \
  -v target_app_id="${TARGET_APP_ID}" \
  -U "${POSTGRES_USER}" \
  -d "${POSTGRES_DB}" < "${MIGRATION_PATH}"

result="$(
  docker exec -i "${POSTGRES_CONTAINER}" psql \
    -At \
    -v ON_ERROR_STOP=1 \
    -U "${POSTGRES_USER}" \
    -d "${POSTGRES_DB}" <<SQL
SELECT 'messages_zero', COUNT(*) FROM protocol_messages WHERE app_id = 0;
SELECT 'messages_target', COUNT(*) FROM protocol_messages WHERE app_id = ${TARGET_APP_ID};
SELECT 'messages_existing', COUNT(*) FROM protocol_messages WHERE app_id = 77;
SELECT 'dialogs_zero', COUNT(*) FROM dialogs WHERE app_id = 0;
SELECT 'dialogs_target', COUNT(*) FROM dialogs WHERE app_id = ${TARGET_APP_ID};
SELECT 'dialogs_existing', COUNT(*) FROM dialogs WHERE app_id = 77;
SELECT 'message_lookup_index', COUNT(*) FROM pg_indexes WHERE indexname = 'idx_protocol_messages_app_protocol_message_id';
SELECT 'dialog_identity_index', COUNT(*) FROM pg_indexes WHERE indexname = 'uq_dialogs_owner_identity';
SQL
)"

for expected in \
  "messages_zero|0" \
  "messages_target|1" \
  "messages_existing|1" \
  "dialogs_zero|0" \
  "dialogs_target|1" \
  "dialogs_existing|1" \
  "message_lookup_index|1" \
  "dialog_identity_index|1"; do
  if ! grep -qx "${expected}" <<<"${result}"; then
    echo "missing expected PostgreSQL migration smoke row: ${expected}" >&2
    echo "${result}" >&2
    exit 1
  fi
done

echo "legacy app_id=0 postgres migration smoke ok target_app_id=${TARGET_APP_ID}"
