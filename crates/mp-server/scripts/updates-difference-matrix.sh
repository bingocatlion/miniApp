#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BACKEND_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
REPO_ROOT="$(cd "${BACKEND_DIR}/.." && pwd)"
BACKEND_MANIFEST="${BACKEND_DIR}/Cargo.toml"
SDK_CORE_MANIFEST="${REPO_ROOT}/sdk-workspace/core/Cargo.toml"

check_only="false" # true | false
dry_run="false"    # true | false

show_help() {
  cat <<'EOF'
Usage: bash backend/scripts/updates-difference-matrix.sh [options]

Options:
  --check-only   Run cargo check only (skip cargo test)
  --dry-run      Print commands without executing
  -h, --help     Show help

Examples:
  bash backend/scripts/updates-difference-matrix.sh
  bash backend/scripts/updates-difference-matrix.sh --check-only
  bash backend/scripts/updates-difference-matrix.sh --dry-run
EOF
}

run_cmd() {
  local cmd=("$@")
  if [[ "${dry_run}" == "true" ]]; then
    echo "[dry-run] ${cmd[*]}"
    return 0
  fi
  "${cmd[@]}"
}

print_step() {
  echo ""
  echo ">>> $1"
}

parse_args() {
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --check-only)
        check_only="true"
        ;;
      --dry-run)
        dry_run="true"
        ;;
      -h|--help)
        show_help
        exit 0
        ;;
      *)
        echo "Unknown option: $1" >&2
        show_help
        exit 2
        ;;
    esac
    shift
  done
}

main() {
  parse_args "$@"

  echo "Updates difference matrix runner"
  echo "  check_only : ${check_only}"
  echo "  dry_run    : ${dry_run}"

  print_step "Backend: cargo check"
  run_cmd cargo check --manifest-path "${BACKEND_MANIFEST}" -q

  print_step "SDK(core): cargo check"
  run_cmd cargo check --manifest-path "${SDK_CORE_MANIFEST}" -q

  if [[ "${check_only}" == "true" ]]; then
    echo ""
    echo "Done."
    return 0
  fi

  print_step "Backend: updates_handlers tests"
  run_cmd cargo test --manifest-path "${BACKEND_MANIFEST}" --lib updates_handlers -- --nocapture

  print_step "Backend: update_state tests"
  run_cmd cargo test --manifest-path "${BACKEND_MANIFEST}" --lib update_state -- --nocapture

  print_step "SDK(core): update_state tests"
  run_cmd cargo test --manifest-path "${SDK_CORE_MANIFEST}" --lib update_state -- --nocapture

  echo ""
  echo "Done."
}

main "$@"

