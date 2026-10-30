#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/uakweb-production-alert-acceptance.XXXXXX")"
NETWORK="uakweb-production-alert-acceptance-net"
METRICS_CONTAINER="uakweb-production-alert-acceptance-metrics"
PROM_CONTAINER="uakweb-production-alert-acceptance-prometheus"
PROM_PORT="${PRODUCTION_ALERT_PROMETHEUS_PORT:-19099}"
REPORT_FILE="${PRODUCTION_ALERT_REPORT_FILE:-}"
ALERTS=(
  RpcLatencyHigh
  WebSocketDropSpike
  OfflineQueueBacklogHigh
  HighCPU
  HighMemory
  DbSlowQueryHigh
  FoundationDbProbeDown
  BackendUpdatesCleanupQueueBacklogHigh
)

report() {
  printf '%s\n' "$1"
  if [[ -n "$REPORT_FILE" ]]; then
    printf '%s\n' "$1" >>"$REPORT_FILE"
  fi
}

remove_resources() {
  docker rm -f "$PROM_CONTAINER" "$METRICS_CONTAINER" >/dev/null 2>&1 || true
  docker network rm "$NETWORK" >/dev/null 2>&1 || true
}

cleanup() {
  remove_resources
  if docker ps -a --format '{{.Names}}' | grep -Fxq "$PROM_CONTAINER" ||
    docker ps -a --format '{{.Names}}' | grep -Fxq "$METRICS_CONTAINER" ||
    docker network inspect "$NETWORK" >/dev/null 2>&1 ||
    lsof -nP -iTCP:"$PROM_PORT" -sTCP:LISTEN >/dev/null 2>&1; then
    report "production_alert_residue=dirty"
  else
    report "production_alert_residue=clean"
  fi
  rm -rf "$WORK_DIR"
}
trap cleanup EXIT

# Interrupted runs must not leak into the next acceptance run.
remove_resources
mkdir -p "$WORK_DIR"
printf 'firing\n' >"$WORK_DIR/mode"
if [[ -n "$REPORT_FILE" ]]; then
  : >"$REPORT_FILE"
fi

cat >"$WORK_DIR/metrics_server.py" <<'PY'
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from threading import Lock

mode_path = Path("/srv/mode")
lock = Lock()
counters = {"rpc": 0, "ws_close": 0, "cpu_idle": 0, "db_slow": 0}


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path != "/metrics":
            self.send_response(404)
            self.end_headers()
            return
        mode = mode_path.read_text().strip()
        with lock:
            counters["rpc"] += 200
            if mode == "firing":
                counters["ws_close"] += 200
                counters["db_slow"] += 2
            else:
                counters["cpu_idle"] += 200
            rpc_fast = counters["rpc"] if mode != "firing" else 0
            payload = f'''# TYPE backend_rpc_request_duration_seconds histogram
backend_rpc_request_duration_seconds_bucket{{le="0.5"}} {rpc_fast}
backend_rpc_request_duration_seconds_bucket{{le="1"}} {counters["rpc"]}
backend_rpc_request_duration_seconds_bucket{{le="+Inf"}} {counters["rpc"]}
backend_rpc_request_duration_seconds_sum {counters["rpc"] * (0.1 if mode != "firing" else 0.9)}
backend_rpc_request_duration_seconds_count {counters["rpc"]}
# TYPE backend_ws_connection_close_total counter
backend_ws_connection_close_total {counters["ws_close"]}
# TYPE backend_im_offline_queue_size gauge
backend_im_offline_queue_size {100001 if mode == "firing" else 0}
# TYPE node_cpu_seconds_total counter
node_cpu_seconds_total{{mode="idle",cpu="0"}} {counters["cpu_idle"]}
# TYPE node_memory_MemAvailable_bytes gauge
node_memory_MemAvailable_bytes {5 if mode == "firing" else 95}
# TYPE node_memory_MemTotal_bytes gauge
node_memory_MemTotal_bytes 100
# TYPE backend_db_slow_queries_total counter
backend_db_slow_queries_total {counters["db_slow"]}
# TYPE probe_success gauge
probe_success{{job="foundationdb"}} {0 if mode == "firing" else 1}
# TYPE updates_cleanup_queue_size gauge
updates_cleanup_queue_size {1001 if mode == "firing" else 0}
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

cp "$ROOT_DIR/backend/config/prometheus/alerts.backend.rules.yml" "$WORK_DIR/alerts.backend.rules.yml"
cp "$ROOT_DIR/backend/config/monitoring/alerts.updates.rules.yml" "$WORK_DIR/alerts.updates.rules.yml"
cat >"$WORK_DIR/prometheus.yml" <<'EOF'
global:
  scrape_interval: 1s
  evaluation_interval: 5s
rule_files:
  - /etc/prometheus/alerts.backend.rules.yml
  - /etc/prometheus/alerts.updates.rules.yml
scrape_configs:
  - job_name: backend
    honor_labels: true
    static_configs:
      - targets: ["metrics:8000"]
EOF

wait_for_ready() {
  local deadline=$((SECONDS + 60))
  until curl -fsS "http://127.0.0.1:${PROM_PORT}/-/ready" >/dev/null; do
    if ((SECONDS >= deadline)); then
      report "production_alert_error=prometheus_not_ready"
      return 1
    fi
    sleep 1
  done
}

wait_for_alert_state() {
  local expected="$1"
  local timeout="$2"
  local deadline=$((SECONDS + timeout))
  while ((SECONDS < deadline)); do
    local payload missing alert state
    payload="$(curl -fsS "http://127.0.0.1:${PROM_PORT}/api/v1/rules?type=alert")"
    missing=0
    for alert in "${ALERTS[@]}"; do
      state="$(printf '%s' "$payload" | jq -r --arg alert "$alert" \
        '[.data.groups[].rules[] | select(.name == $alert) | .state][0] // "missing"')"
      if [[ "$state" != "$expected" ]]; then
        missing=1
        break
      fi
    done
    if [[ "$missing" == 0 ]]; then
      report "production_alert_state=${expected} alerts=${ALERTS[*]} timestamp=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
      return 0
    fi
    sleep 5
  done
  curl -fsS "http://127.0.0.1:${PROM_PORT}/api/v1/rules?type=alert" |
    jq -c '[.data.groups[].rules[] | select(.name as $name | $ARGS.positional | index($name)) | {name,state,health}]' \
      --args "${ALERTS[@]}" >&2
  return 1
}

docker network create "$NETWORK" >/dev/null
docker run -d --rm --name "$METRICS_CONTAINER" --network "$NETWORK" --network-alias metrics \
  -v "$WORK_DIR:/srv" python:3.11 python /srv/metrics_server.py >/dev/null
docker run -d --rm --name "$PROM_CONTAINER" --network "$NETWORK" \
  -p "127.0.0.1:${PROM_PORT}:9090" \
  -v "$WORK_DIR/prometheus.yml:/etc/prometheus/prometheus.yml:ro" \
  -v "$WORK_DIR/alerts.backend.rules.yml:/etc/prometheus/alerts.backend.rules.yml:ro" \
  -v "$WORK_DIR/alerts.updates.rules.yml:/etc/prometheus/alerts.updates.rules.yml:ro" \
  prom/prometheus:v3.1.0 --config.file=/etc/prometheus/prometheus.yml >/dev/null

wait_for_ready
report "production_alert_rules=original backend_sha256=$(shasum -a 256 "$WORK_DIR/alerts.backend.rules.yml" | awk '{print $1}') updates_sha256=$(shasum -a 256 "$WORK_DIR/alerts.updates.rules.yml" | awk '{print $1}')"
wait_for_alert_state firing 780
printf 'recovered\n' >"$WORK_DIR/mode"
wait_for_alert_state inactive 420
