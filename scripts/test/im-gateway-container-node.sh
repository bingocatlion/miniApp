#!/bin/bash
# Runs one Wire2 test node from a local image on Linux or Docker Desktop.
set -euo pipefail
: "${MP_TEST_STANDALONE_GATEWAY_IMAGE:?}" "${IM_JWT_KEY_FILE:?}" "${MP_WIRE2_SIGNED_KEYSET:?}"
: "${TLS_CERT_PATH:?}" "${TLS_KEY_PATH:?}"

# Rewrites the host of a loopback-only fixture URL without printing its credentials.
desktop_fixture_url() {
  local pattern='^((postgres|postgresql|redis|rediss|http|https)://([^/?#]*@)?)(127\.0\.0\.1|localhost)(:[0-9]+)?([/?#].*)?$'
  if [[ ! "$2" =~ $pattern ]]; then
    printf 'Docker Desktop requires a loopback %s\n' "$1" >&2
    return 1
  fi
  printf '%shost.docker.internal%s%s' "${BASH_REMATCH[1]}" "${BASH_REMATCH[5]:-}" "${BASH_REMATCH[6]:-}"
}

network_args=(--network host --env SERVER_HOST=127.0.0.1)
if [[ "$(uname -s)" == Darwin ]]; then
  : "${SERVER_PORT:?}" "${DATABASE_URL:?}" "${REDIS_URL:?}"
  DATABASE_URL=$(desktop_fixture_url DATABASE_URL "$DATABASE_URL")
  REDIS_URL=$(desktop_fixture_url REDIS_URL "$REDIS_URL")
  export DATABASE_URL REDIS_URL
  if [[ -n "${DEVICE_TOKEN_VAULT_ADDR:-}" ]]; then
    DEVICE_TOKEN_VAULT_ADDR=$(desktop_fixture_url DEVICE_TOKEN_VAULT_ADDR "$DEVICE_TOKEN_VAULT_ADDR")
    export DEVICE_TOKEN_VAULT_ADDR
  fi
  # The Rust fixture clears its child environment, including the user's usual Docker CLI paths.
  export PATH="$PATH:/usr/local/bin:/opt/homebrew/bin"
  network_args=(--publish "127.0.0.1:$SERVER_PORT:$SERVER_PORT" --env SERVER_HOST=0.0.0.0)
fi

# The test's enclosing directory remains private on the host. The container's
# non-root user sees only this child directory via the read-only bind mount.
keys="$(mktemp -d "$(dirname "$IM_JWT_KEY_FILE")/container.XXXXXX")"
chmod 0755 "$keys"
install -m 0444 "$IM_JWT_KEY_FILE" "$keys/im-jwt.key"
install -m 0444 "$MP_WIRE2_SIGNED_KEYSET" "$keys/keyset.json"
install -m 0444 "$TLS_CERT_PATH" "$keys/cert.pem"
install -m 0444 "$TLS_KEY_PATH" "$keys/tls.key"

mount_path=/run/mp-im-fixture
args=(
  run --rm --pull=never --label mp.im-image-test=true "${network_args[@]}"
  --volume "$keys:$mount_path:ro"
  --env "IM_JWT_KEY_FILE=$mount_path/im-jwt.key"
  --env "MP_WIRE2_SIGNED_KEYSET=$mount_path/keyset.json"
  --env "TLS_CERT_PATH=$mount_path/cert.pem"
  --env "TLS_KEY_PATH=$mount_path/tls.key"
)
for name in RUN_MODE RUST_LOG SERVER_PORT APP_TLS_ENABLED DATABASE_URL REDIS_URL REDIS_KEY_PREFIX \
    MP_IM_POD_UID UPDATES_CLUSTER_TOTAL_SHARDS MP_WIRE2_SERVER_STATIC_KEYS MP_WIRE2_ENVELOPE_V2_HOSTS \
    UPDATES_EVENT_BUS_BACKEND EXTERNAL_PUSH_RETRY_WORKER_ENABLED EXTERNAL_PUSH_RETRY_WORKER_INTERVAL_SECONDS \
    EXTERNAL_PUSH_RETRY_WORKER_BATCH_SIZE DEVICE_TOKEN_KEY_PROVIDER DEVICE_TOKEN_VAULT_ADDR \
    DEVICE_TOKEN_VAULT_TOKEN; do
  args+=(--env "$name")
done

# The test signals this PID and Docker forwards SIGTERM to the gateway entry point.
exec docker "${args[@]}" "$MP_TEST_STANDALONE_GATEWAY_IMAGE"
