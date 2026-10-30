#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORK_DIR="$(mktemp -d "/Volumes/CodeMain/tmp/uakweb-business-alert-acceptance.XXXXXX")"
NETWORK="uakweb-business-alert-acceptance-net"
METRICS_CONTAINER="uakweb-business-alert-acceptance-metrics"
PROM_CONTAINER="uakweb-business-alert-acceptance-prometheus"
PROM_PORT="${BUSINESS_ALERT_PROMETHEUS_PORT:-19097}"
REPORT_FILE="${BUSINESS_ALERT_REPORT_FILE:-}"
ALERTS=(
  RpcErrorRateHigh
  MessageDeliveryFailureHigh
  UpdatesGetDifferenceLatencyHigh
  PushTerminalFailureHigh
  FileUploadFailureHigh
  AuthorizationPolicyRepairFailures
  AuthorizationPolicyRepairStalled
  AuthorizationPolicyEventOutboxFailures
  AuthorizationPolicyEventOutboxDeliveryStalled
  AuthSessionOutboxFailures
  AuthSessionOutboxDeliveryStalled
)

cleanup() {
  docker rm -f "$PROM_CONTAINER" "$METRICS_CONTAINER" >/dev/null 2>&1 || true
  docker network rm "$NETWORK" >/dev/null 2>&1 || true
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

# A prior interrupted acceptance run must not block or leak into this one.
cleanup
mkdir -p "$WORK_DIR"

wait_for_ready() {
  local deadline=$((SECONDS + 60))
  until curl -fsS "http://127.0.0.1:${PROM_PORT}/-/ready" >/dev/null; do
    if (( SECONDS >= deadline )); then
      echo "Prometheus did not become ready" >&2
      return 1
    fi
    sleep 1
  done
}

wait_for_alert_state() {
  local expected="$1"
  local deadline=$((SECONDS + 120))
  while (( SECONDS < deadline )); do
    local payload
    payload="$(curl -fsS "http://127.0.0.1:${PROM_PORT}/api/v1/rules?type=alert" || true)"
    if [[ -z "$payload" ]]; then
      sleep 2
      continue
    fi
    local missing=0
    for alert in "${ALERTS[@]}"; do
      local state
      state="$(printf '%s' "$payload" | jq -r --arg alert "$alert" '
        [.data.groups[].rules[] | select(.name == $alert) | .state][0] // "missing"
      ')"
      if [[ "$state" != "$expected" ]]; then
        missing=1
        break
      fi
    done
    if [[ "$missing" == 0 ]]; then
      local line="business_alert_state=${expected} alerts=${ALERTS[*]}"
      printf '%s\n' "$line"
      if [[ -n "$REPORT_FILE" ]]; then
        printf '%s\n' "$line" >>"$REPORT_FILE"
      fi
      return 0
    fi
    sleep 2
  done
  curl -fsS "http://127.0.0.1:${PROM_PORT}/api/v1/rules?type=alert" |
    jq -c '[.data.groups[].rules[] | select(.name as $name | $ARGS.positional | index($name)) | {name,state,health}]' \
      --args "${ALERTS[@]}" >&2
  return 1
}

printf 'firing\n' >"$WORK_DIR/mode"
if [[ -n "$REPORT_FILE" ]]; then
  : >"$REPORT_FILE"
fi
cat >"$WORK_DIR/metrics_server.py" <<'PY'
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from threading import Lock
import time

mode_path = Path("/srv/mode")
lock = Lock()
counters = {
    "rpc_ok": 0,
    "rpc_error": 0,
    "delivered": 0,
    "failed": 0,
    "terminal": 0,
    "file_ok": 0,
    "file_error": 0,
    "repair_errors": 0,
    "policy_event_failures": 0,
    "auth_session_failures": 0,
}


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path != "/metrics":
            self.send_response(404)
            self.end_headers()
            return
        mode = mode_path.read_text().strip()
        with lock:
            counters["rpc_ok"] += 120
            counters["delivered"] += 120
            counters["file_ok"] += 120
            if mode == "firing":
                counters["rpc_error"] += 120
                counters["failed"] += 120
                counters["terminal"] += 120
                counters["file_error"] += 120
                counters["repair_errors"] += 120
                counters["policy_event_failures"] += 120
                counters["auth_session_failures"] += 120
            repair_last_success = int(time.time()) - 1000 if mode == "firing" else int(time.time())
            policy_event_last_success = int(time.time()) - 1000 if mode == "firing" else int(time.time())
            auth_session_last_success = int(time.time()) - 1000 if mode == "firing" else int(time.time())
            payload = f'''# TYPE backend_rpc_requests_total counter
backend_rpc_requests_total{{status="ok"}} {counters["rpc_ok"]}
backend_rpc_requests_total{{status="error"}} {counters["rpc_error"]}
# TYPE backend_im_messages_delivered_total counter
backend_im_messages_delivered_total{{delivery_stage="websocket"}} {counters["delivered"]}
# TYPE backend_im_messages_failed_total counter
backend_im_messages_failed_total{{delivery_stage="websocket"}} {counters["failed"]}
# TYPE updates_get_difference_latency_ms gauge
updates_get_difference_latency_ms {6000 if mode == "firing" else 0}
# TYPE backend_updates_external_push_retry_total counter
backend_updates_external_push_retry_total{{result="terminal"}} {counters["terminal"]}
# TYPE backend_file_operations_total counter
backend_file_operations_total{{operation="upload",status="ok"}} {counters["file_ok"]}
backend_file_operations_total{{operation="upload",status="error"}} {counters["file_error"]}
# TYPE authorization_policy_repair_errors_total counter
authorization_policy_repair_errors_total {counters["repair_errors"]}
# TYPE authorization_policy_repair_runs_total counter
authorization_policy_repair_runs_total 1
# TYPE authorization_policy_repair_last_success_timestamp_seconds gauge
authorization_policy_repair_last_success_timestamp_seconds {repair_last_success}
# TYPE authorization_policy_event_outbox_failures_total counter
authorization_policy_event_outbox_failures_total {counters["policy_event_failures"]}
# TYPE authorization_policy_event_outbox_delivered_total counter
authorization_policy_event_outbox_delivered_total 1
# TYPE authorization_policy_event_outbox_last_success_timestamp_seconds gauge
authorization_policy_event_outbox_last_success_timestamp_seconds {policy_event_last_success}
# TYPE auth_session_outbox_failures_total counter
auth_session_outbox_failures_total {counters["auth_session_failures"]}
# TYPE auth_session_outbox_delivered_total counter
auth_session_outbox_delivered_total 1
# TYPE auth_session_outbox_last_success_timestamp_seconds gauge
auth_session_outbox_last_success_timestamp_seconds {auth_session_last_success}
'''.encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/plain; version=0.0.4")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def log_message(self, *_):
        return


HTTPServer(("0.0.0.0", 8000), Handler).serve_forever()
PY
cp "$ROOT_DIR/backend/config/prometheus/alerts.backend.rules.yml" "$WORK_DIR/alerts.yml"
sed -i.bak -E 's/^([[:space:]]*)for: (5m|10m)$/\1for: 5s/' "$WORK_DIR/alerts.yml"
sed -i.bak -E 's/\[5m\]/[10s]/g' "$WORK_DIR/alerts.yml"
sed -i.bak -E 's/\[10m\]/[10s]/g' "$WORK_DIR/alerts.yml"
sed -i.bak -E 's/> 900/> 15/g' "$WORK_DIR/alerts.yml"
rm -f "$WORK_DIR/alerts.yml.bak"
cat >"$WORK_DIR/prometheus.yml" <<'EOF'
global:
  scrape_interval: 1s
  evaluation_interval: 1s
rule_files:
  - /etc/prometheus/alerts.yml
scrape_configs:
  - job_name: backend
    static_configs:
      - targets: ["metrics:8000"]
EOF

docker network create "$NETWORK" >/dev/null
docker run -d --rm --name "$METRICS_CONTAINER" --network "$NETWORK" --network-alias metrics \
  -v "$WORK_DIR:/srv" python:3.11 python /srv/metrics_server.py >/dev/null
docker run -d --rm --name "$PROM_CONTAINER" --network "$NETWORK" \
  -p "127.0.0.1:${PROM_PORT}:9090" \
  -v "$WORK_DIR/prometheus.yml:/etc/prometheus/prometheus.yml:ro" \
  -v "$WORK_DIR/alerts.yml:/etc/prometheus/alerts.yml:ro" \
  prom/prometheus:v3.1.0 --config.file=/etc/prometheus/prometheus.yml >/dev/null

wait_for_ready
wait_for_alert_state firing
printf 'recovered\n' >"$WORK_DIR/mode"
wait_for_alert_state inactive
