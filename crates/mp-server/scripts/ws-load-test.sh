#!/usr/bin/env bash
set -euo pipefail

: "${WS_URL:=ws://127.0.0.1:8080/ws}"
: "${WS_CONNECTIONS:=100}"
: "${WS_RAMP_DELAY_MS:=5}"
: "${WS_DURATION_SECS:=30}"
: "${WS_PING_INTERVAL_SECS:=10}"
: "${WS_CONNECT_TIMEOUT_SECS:=5}"
: "${WS_READ_TIMEOUT_SECS:=30}"
: "${WS_REPORT_PATH:=}"

export WS_URL
export WS_CONNECTIONS
export WS_RAMP_DELAY_MS
export WS_DURATION_SECS
export WS_PING_INTERVAL_SECS
export WS_CONNECT_TIMEOUT_SECS
export WS_READ_TIMEOUT_SECS
export WS_REPORT_PATH

echo "Running ws load test against ${WS_URL}"
if [[ -n "${WS_REPORT_PATH}" ]]; then
  echo "Writing report to ${WS_REPORT_PATH}"
fi
cargo run --example ws_load_test --manifest-path im-protocol/Cargo.toml
