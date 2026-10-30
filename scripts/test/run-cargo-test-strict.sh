#!/usr/bin/env bash
set -euo pipefail

label=""
skip_pattern='⚠️ Skipping|Skipping'

usage() {
  echo "Usage: $0 [--label <name>] [--skip-pattern <regex>] -- <command ...>" >&2
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --label)
      [[ $# -ge 2 ]] || { usage; exit 2; }
      label="$2"
      shift 2
      ;;
    --skip-pattern)
      [[ $# -ge 2 ]] || { usage; exit 2; }
      skip_pattern="$2"
      shift 2
      ;;
    --)
      shift
      break
      ;;
    *)
      usage
      exit 2
      ;;
  esac
done

if [[ $# -eq 0 ]]; then
  usage
  exit 2
fi

output_file="$(mktemp)"
trap 'rm -f "$output_file"' EXIT

set +e
"$@" >"$output_file" 2>&1
status=$?
set -e

cat "$output_file"

if [[ $status -ne 0 ]]; then
  exit "$status"
fi

if grep -Eq "$skip_pattern" "$output_file"; then
  if [[ -n "$label" ]]; then
    echo "Strict DB test failed ($label): skipped tests detected." >&2
  else
    echo "Strict DB test failed: skipped tests detected." >&2
  fi
  exit 86
fi
