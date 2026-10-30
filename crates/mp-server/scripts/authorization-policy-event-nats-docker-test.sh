#!/usr/bin/env bash
set -euo pipefail

# Runs the real two-node authorization-policy event fan-out contract.
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "${script_dir}/../.." && pwd)"
project_name="${PROJECT_NAME:-uakweb-authorization-policy-event-nats}"
nats_container="${project_name}-nats"
nats_image="${NATS_IMAGE:-nats:2-alpine}"
nats_port="${NATS_PORT:-4257}"
nats_monitor_port="${NATS_MONITOR_PORT:-8257}"
protoc_bin="${PROTOC:-$(command -v protoc 2>/dev/null || true)}"
owns_target_dir=false
if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
  target_dir="${CARGO_TARGET_DIR}"
else
  target_dir="$(mktemp -d /Volumes/CodeMain/tmp/uakweb-authorization-policy-event-nats.XXXXXX)"
  owns_target_dir=true
fi

case "${target_dir}" in
  /Volumes/CodeMain/tmp|/Volumes/CodeMain/tmp/*) ;;
  *) echo "CARGO_TARGET_DIR must be within /Volumes/CodeMain/tmp." >&2; exit 1 ;;
esac

if [[ ! -x "${protoc_bin}" ]]; then
  for candidate in /usr/local/bin/protoc /opt/homebrew/bin/protoc /opt/homebrew/opt/protobuf/bin/protoc; do
    if [[ -x "${candidate}" ]]; then protoc_bin="${candidate}"; break; fi
  done
fi

cleanup() {
  docker rm -f "${nats_container}" >/dev/null 2>&1 || true
  if [[ "${owns_target_dir}" == true ]]; then
    find "${target_dir}" -depth -delete >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT HUP INT TERM

docker version >/dev/null
[[ -x "${protoc_bin}" ]] || { echo "A usable protoc binary is required." >&2; exit 1; }
command -v nc >/dev/null 2>&1 || { echo "nc is required for NATS client-port readiness." >&2; exit 1; }
docker image inspect "${nats_image}" >/dev/null

# Build before starting NATS. A cold Cargo build can take longer than a
# disposable broker's lifetime in CI, which otherwise produces a false
# connection-refused failure after the broker has exited.
cd "${repo_root}"
PROTOC="${protoc_bin}" \
  CARGO_TARGET_DIR="${target_dir}" \
  cargo test --manifest-path backend/Cargo.toml --no-default-features \
    --features mq-nats --test authorization_policy_event_nats_two_node_contract_test \
    --no-run

docker rm -f "${nats_container}" >/dev/null 2>&1 || true
docker run -d --name "${nats_container}" \
  -p "127.0.0.1:${nats_port}:4222" \
  -p "127.0.0.1:${nats_monitor_port}:8222" \
  "${nats_image}" -js -m 8222 >/dev/null

for _ in $(seq 1 60); do
  if curl -fsS "http://127.0.0.1:${nats_monitor_port}/jsz" >/dev/null 2>&1 \
    && nc -z -w 1 127.0.0.1 "${nats_port}" >/dev/null 2>&1; then
    PROTOC="${protoc_bin}" \
      UAKWEB_TEST_NATS_URL="nats://127.0.0.1:${nats_port}" \
      CARGO_TARGET_DIR="${target_dir}" \
      cargo test --manifest-path backend/Cargo.toml --no-default-features \
        --features mq-nats --test authorization_policy_event_nats_two_node_contract_test \
        -- --ignored --nocapture --test-threads=1
    exit 0
  fi
  sleep 1
done

docker logs "${nats_container}" >&2 || true
echo "NATS JetStream did not become available in time." >&2
exit 1
