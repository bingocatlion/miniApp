#!/bin/bash
# Runs one Wire2 test node from the image built on this Linux host.
set -euo pipefail
: "${MP_TEST_STANDALONE_GATEWAY_IMAGE:?}" "${IM_JWT_KEY_FILE:?}" "${MP_WIRE2_SIGNED_KEYSET:?}"
: "${TLS_CERT_PATH:?}" "${TLS_KEY_PATH:?}"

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
  run --rm --pull=never --network host --label mp.im-image-test=true
  --volume "$keys:$mount_path:ro"
  --env SERVER_HOST=127.0.0.1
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
