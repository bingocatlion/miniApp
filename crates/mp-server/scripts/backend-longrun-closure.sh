#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TODO_DOC="${ROOT_DIR}/docs/uk-sdk-updates_TODO任务.md"
OUT_DIR="${ROOT_DIR}/docs/longrun"
INDEX_FILE="${OUT_DIR}/INDEX.md"
NO_VALIDATE="${1:-}"

mkdir -p "${OUT_DIR}"

timestamp="$(date "+%Y-%m-%d_%H%M%S")"
report_file="${OUT_DIR}/backend_longrun_status_${timestamp}.md"
latest_file="${OUT_DIR}/backend_longrun_status_latest.md"

checked_count="$( (rg -n "^- \\[x\\]" "${TODO_DOC}" || true) | wc -l | tr -d ' ' )"
unchecked_count="$( (rg -n "^- \\[ \\]" "${TODO_DOC}" || true) | wc -l | tr -d ' ' )"
total_count="$((checked_count + unchecked_count))"
if [[ "${total_count}" -eq 0 ]]; then
  completion="0.00"
else
  completion="$(awk "BEGIN { printf \"%.2f\", (${checked_count} * 100.0) / ${total_count} }")"
fi

{
  echo "# Backend Longrun Closure Snapshot"
  echo
  echo "- Generated At: $(date "+%Y-%m-%d %H:%M:%S %z")"
  echo "- Source TODO: ${TODO_DOC}"
  echo "- Checked: ${checked_count}"
  echo "- Unchecked: ${unchecked_count}"
  echo "- Total: ${total_count}"
  echo "- Completion: ${completion}%"
  echo
  echo "## Remaining Task Queue (Top 200)"
  echo
  rg -n "^- \\[ \\] \\*\\*P" "${TODO_DOC}" | head -n 200 || true
  echo
  echo "## Remaining Task Distribution By Phase"
  echo
  rg -n "^- \\[ \\] \\*\\*P[0-9]+-" "${TODO_DOC}" \
    | sed -E 's/^[0-9]+:- \[ \] \*\*(P[0-9]+)-.*/\1/' \
    | sort \
    | uniq -c \
    | awk '{ printf("- %s: %s\n", $2, $1) }' || true
  echo
  echo "## Validation"
  echo
} > "${report_file}"

if [[ "${NO_VALIDATE}" == "--no-validate" ]]; then
  {
    echo "- Skipped (\`--no-validate\`)"
  } >> "${report_file}"
else
  declare -a commands=(
    "cargo test --manifest-path Cargo.toml --lib updates::manager::tests:: -- --nocapture"
    "cargo test --manifest-path Cargo.toml --lib messaging::update_state::tests:: -- --nocapture"
    "cargo test --manifest-path Cargo.toml --lib messaging::updates_handlers::tests:: -- --nocapture"
    "cargo check --manifest-path Cargo.toml"
  )

  for cmd in "${commands[@]}"; do
    if bash -lc "cd '${ROOT_DIR}' && ${cmd}" >/tmp/backend_longrun_cmd.log 2>&1; then
      echo "- PASS: \`${cmd}\`" >> "${report_file}"
    else
      echo "- FAIL: \`${cmd}\`" >> "${report_file}"
      echo "### Failure Log (\`${cmd}\`)" >> "${report_file}"
      echo '```text' >> "${report_file}"
      cat /tmp/backend_longrun_cmd.log >> "${report_file}"
      echo '```' >> "${report_file}"
      cp "${report_file}" "${latest_file}"
      exit 1
    fi
  done
fi

cp "${report_file}" "${latest_file}"

if [[ ! -f "${INDEX_FILE}" ]]; then
  {
    echo "# Backend Longrun Snapshot Index"
    echo
  } > "${INDEX_FILE}"
fi

{
  echo "- [$(basename "${report_file}")](./$(basename "${report_file}"))"
} >> "${INDEX_FILE}"

echo "Report generated: ${report_file}"
echo "Latest pointer: ${latest_file}"
