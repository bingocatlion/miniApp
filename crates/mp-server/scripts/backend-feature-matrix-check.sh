#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT_DIR}"

run_cmd() {
  local cmd="$1"
  echo
  echo "[backend-feature-matrix] ${cmd}"
  eval "${cmd}"
}

run_cmd "cargo check --manifest-path Cargo.toml"
run_cmd "cargo check --manifest-path Cargo.toml --no-default-features"
run_cmd "cargo test --manifest-path Cargo.toml --lib updates::perf::tests:: -- --nocapture"
run_cmd "cargo test --manifest-path Cargo.toml --lib updates::perf::tests:: --no-default-features -- --nocapture"
run_cmd "cargo test --manifest-path Cargo.toml --lib updates::perf::tests:: --no-default-features --features kv-fjall -- --nocapture"

echo
echo "[backend-feature-matrix] all checks passed."
