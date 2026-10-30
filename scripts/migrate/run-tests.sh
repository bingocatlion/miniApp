#!/usr/bin/env bash
# Workspace test orchestration for the migrated crates (code migration S2).
#
#   scripts/migrate/run-tests.sh            # uses DATABASE_URL/TEST_DATABASE_URL from env, or starts test-env
#   scripts/migrate/run-tests.sh pass-a     # only pass A
#   scripts/migrate/run-tests.sh pass-b     # only pass B
#   MP_TEST_SCOPE="-p mp-server" scripts/migrate/run-tests.sh   # pass A limited to one package
#   MP_TEST_FEATURES=p2p MP_TEST_SCOPE="-p mp-server" scripts/migrate/run-tests.sh   # also build/run optional backend features
#     (backend `p2p` is OFF by default, user decision 2026-10-27; its PG target runs only when p2p is enabled)
#
# Why two passes (pre-existing upstream test design, kept as-is):
#  * Many unit tests build `UpdatesManager::with_config(UpdatesConfig::default())`, whose default storage is
#    Diesel *when DATABASE_URL is set* — with a shared database their in-memory expectations break. upstream ran
#    them without DATABASE_URL. Pass A therefore runs the whole workspace WITHOUT DATABASE_URL/REDIS_URL;
#    PostgreSQL-backed contract tests ported from SQLite use TEST_DATABASE_URL (fresh database per test).
#  * PostgreSQL integration tests were run by upstream docker runners, one target at a time, against a FRESH
#    database with --test-threads=1. Pass B reproduces that: one fresh database per target (plus the target's
#    pre-provisioned migration where the runner applied one).
# Network-isolated runs: NO_PROXY covers loopback so macOS system proxies do not intercept local mock servers.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "${ROOT}"
MODE="${1:-all}"
LOG_DIR="${MP_TEST_LOG_DIR:-${ROOT}/target/test-logs}"
mkdir -p "${LOG_DIR}"
export NO_PROXY="127.0.0.1,localhost,::1" no_proxy="127.0.0.1,localhost,::1"

log() { echo "[run-tests] $*" >&2; }

SERVER_URL="${TEST_DATABASE_URL:-${DATABASE_URL:-}}"
if [[ -z "${SERVER_URL}" ]]; then
  log "no TEST_DATABASE_URL/DATABASE_URL: starting throwaway services"
  eval "$(scripts/migrate/test-env.sh up)"
  SERVER_URL="${TEST_DATABASE_URL}"
fi
ADMIN_URL="${SERVER_URL}"

# psql against the server (host psql if present, else the throwaway container).
run_psql() { # db sql
  local url="${ADMIN_URL%/*}/$1"
  if command -v psql >/dev/null 2>&1; then psql "${url}" -v ON_ERROR_STOP=1 -qc "$2" >/dev/null
  else docker exec -i "${MP_TEST_ENV_ID:-mp-mig}-pg" psql -U postgres -d "$1" -v ON_ERROR_STOP=1 -qc "$2" >/dev/null; fi
}
run_psql_file() { # db file
  local url="${ADMIN_URL%/*}/$1"
  if command -v psql >/dev/null 2>&1; then psql "${url}" -v ON_ERROR_STOP=1 -q -f "$2" >/dev/null
  else docker exec -i "${MP_TEST_ENV_ID:-mp-mig}-pg" psql -U postgres -d "$1" -v ON_ERROR_STOP=1 -q < "$2" >/dev/null; fi
}
fresh_db() { # name -> url
  local name="pb_$1_$$"
  run_psql postgres "DROP DATABASE IF EXISTS \"${name}\"" 2>/dev/null || true
  run_psql postgres "CREATE DATABASE \"${name}\""
  local base="${ADMIN_URL%%\?*}"; base="${base%/*}"; local q=""
  [[ "${ADMIN_URL}" == *\?* ]] && q="?${ADMIN_URL#*\?}"
  echo "${base}/${name}${q}"
}

# message/moderation_report_outbox PG suites were converged into storage_parity_contract_test (ADR-0022 O-6),
# which runs in pass A with a fresh database per test.
# PostgreSQL integration targets run by upstream docker runners. Every test function gets its own fresh database
# (upstream runners used a fresh container per run, often with --exact), single-threaded.
PG_TARGETS=(
  auth_session_outbox_postgres_contract_test auth_session_outbox_postgres_failure_contract_test
  authorization_policy_repository_postgres_contract_test casbin_integration_test db_connection_test
  device_token_endpoint_repository_postgres_contract_test
  dialog_repository_postgres_contract_test updates_postgres_runtime_test
  user_repository_postgres_observability_test device_profile_repository_postgres_contract_test
)
# Library unit tests that need DATABASE_URL (native PostgreSQL paths), selected by substring.
FEATURE_ARGS=()
if [[ -n "${MP_TEST_FEATURES:-}" ]]; then FEATURE_ARGS=(--features "${MP_TEST_FEATURES}"); fi
if [[ ",${MP_TEST_FEATURES:-}," == *",p2p,"* ]]; then PG_TARGETS+=(p2p_mailbox_postgres_test); fi
PG_LIB_FILTERS=(native_postgres native_sql should_revoke_authenticated_postgres_session)
MIG_DIR="crates/mp-server/migrations"          # upstream core group (f2 task 2.6, backend-copy-plan.md §5)
MIG_IM_DIR="crates/mp-server/migrations-im"    # upstream im group, applied after the core group
# Schema a upstream runner pre-provisioned: "" (empty DB), "all" (every migration) or one migration dir.
premigration() {
  case "$1" in
    device_profile_repository_postgres_contract_test|lib:*init_connection*) echo "2026-08-13-000028_create_device_profile_records" ;;
    # 032/033 added tables after the upstream runner was written; without them concurrent first-use ensure_schema
    # races on CREATE TABLE IF NOT EXISTS (recorded defect D-S2-04).
    device_token_endpoint_repository_postgres_contract_test|lib:*device_token_registration*) echo "2026-08-20-000031_create_device_token_endpoints 2026-08-27-000032_create_device_token_key_retirement_audit 2026-08-27-000033_create_device_token_key_retirement_freeze" ;;
    db_connection_test) echo "all" ;;
    *) echo "" ;;
  esac
}
apply_premigration() { # db spec
  case "$2" in
    "") ;;
    all) for d in "${MIG_DIR}" "${MIG_IM_DIR}"; do
           for m in $(ls -d "${d}"/*/ | sort); do [[ -f "${m}up.sql" ]] && run_psql_file "$1" "${m}up.sql"; done
         done ;;
    *) for m in $2; do
         if [[ -d "${MIG_DIR}/${m}" ]]; then run_psql_file "$1" "${MIG_DIR}/${m}/up.sql"; else run_psql_file "$1" "${MIG_IM_DIR}/${m}/up.sql"; fi
       done ;;
  esac
}
# Resolve a test executable (cargo --no-run). Tests are executed directly, not via `cargo test`: on macOS cargo
# injects DYLD_* paths that crash test binaries which re-exec themselves as a child process (device profile
# restart contract: SIGSEGV in the child only under `cargo test`).
test_exe() { # <cargo target args...>
  cargo test -q -p mp-server ${FEATURE_ARGS[@]+"${FEATURE_ARGS[@]}"} "$@" --no-run --message-format json 2>/dev/null | python3 -c '
import sys, json
for line in sys.stdin:
    j = json.loads(line)
    if j.get("reason") == "compiler-artifact" and j.get("executable") and j.get("profile", {}).get("test"):
        print(j["executable"])' | head -n1
}
# run_one <premigration key> <exact test name> <executable>
run_one() {
  local key="$1" name="$2" exe="$3"
  local url; url="$(fresh_db "$(echo "${name}" | tr -c 'a-zA-Z0-9_' '_' | cut -c1-40)")"
  apply_premigration "${url##*/}" "$(premigration "${key}")" 2>/dev/null
  local out rc=0
  out="$(cd crates/mp-server && DATABASE_URL="${url}" UPDATES_POSTGRES_URL="${url}" PROTOCOL_STORAGE_POSTGRES_URL="${url}" \
    DATABASE_BACKEND=postgres env -u REDIS_URL "${exe}" --exact "${name}" --test-threads=1 2>&1)" || rc=$?
  printf '%s\n' "${out}" >>"${LOG_DIR}/pass-b.log"
  # Some binaries can segfault during process exit AFTER libtest reported success: an r2d2 min_idle worker is
  # still in libpq SCRAM/OpenSSL HMAC when OpenSSL's atexit cleanup runs (recorded defect D-S2-05; the test env
  # uses trust auth to avoid it). Report it as
  # its own outcome instead of hiding it or calling it a test failure.
  if [[ $rc -eq 139 ]] && grep -q "^test result: ok. 1 passed" <<<"${out}"; then return 3; fi
  return $rc
}
record() { # rc label
  case "$1" in
    0) pass=$((pass+1)); echo "ok $2" >>"${LOG_DIR}/pass-b-results.txt" ;;
    3) exitcrash=$((exitcrash+1)); echo "ok-exit-segv $2" >>"${LOG_DIR}/pass-b-results.txt" ;;
    *) fail=$((fail+1)); rc=1; echo "FAILED $2" >>"${LOG_DIR}/pass-b-results.txt" ;;
  esac
}
pass_b() {
  rc=0; pass=0; fail=0; exitcrash=0
  : >"${LOG_DIR}/pass-b.log"; : >"${LOG_DIR}/pass-b-results.txt"
  for t in "${PG_TARGETS[@]}"; do
    local exe; exe="$(test_exe --test "$t")"
    local ignored; ignored="$(cargo test -q -p mp-server ${FEATURE_ARGS[@]+"${FEATURE_ARGS[@]}"} --test "$t" -- --list --ignored 2>/dev/null | sed -n 's/: test$//p')"
    for i in ${ignored}; do echo "ignored ${t}::${i}" >>"${LOG_DIR}/pass-b-results.txt"; done
    for name in $(cargo test -q -p mp-server ${FEATURE_ARGS[@]+"${FEATURE_ARGS[@]}"} --test "$t" -- --list 2>/dev/null | sed -n 's/: test$//p' | grep -vxF -e "${ignored:-__none__}"); do
      local r=0; run_one "$t" "$name" "${exe}" || r=$?
      record "$r" "${t}::${name}"
    done
  done
  local libexe; libexe="$(test_exe --lib)"
  for f in "${PG_LIB_FILTERS[@]}"; do
    for name in $(cargo test -q -p mp-server ${FEATURE_ARGS[@]+"${FEATURE_ARGS[@]}"} --lib -- --list 2>/dev/null | sed -n 's/: test$//p' | grep -- "$f"); do
      local r=0; run_one "lib:${name}" "$name" "${libexe}" || r=$?
      record "$r" "lib::${name}"
    done
  done
  log "pass B: ${pass} passed, ${exitcrash} passed-but-segfault-at-exit (macOS D-S2-05), ${fail} failed (details: ${LOG_DIR}/pass-b-results.txt)"
  return $rc
}

# Pass A: whole workspace without shared service URLs. Tests that need DATABASE_URL (the pass B set) are skipped
# here by exact name and executed in pass B, so nothing is silently dropped.
pass_a() {
  local skips=() n
  for t in "${PG_TARGETS[@]}"; do
    for n in $(cargo test -q -p mp-server ${FEATURE_ARGS[@]+"${FEATURE_ARGS[@]}"} --test "$t" -- --list 2>/dev/null | sed -n 's/: test$//p'); do skips+=(--skip "$n"); done
  done
  for f in "${PG_LIB_FILTERS[@]}"; do
    for n in $(cargo test -q -p mp-server ${FEATURE_ARGS[@]+"${FEATURE_ARGS[@]}"} --lib -- --list 2>/dev/null | sed -n 's/: test$//p' | grep -- "$f"); do skips+=(--skip "$n"); done
  done
  log "pass A: workspace without DATABASE_URL/REDIS_URL; ${#skips[@]} pass-B arguments skipped here"
  local rc=0
  env -u DATABASE_URL -u REDIS_URL -u MP_TEST_REDIS_URL -u MP_TEST_NATS_URL \
    -u UPDATES_POSTGRES_URL -u PROTOCOL_STORAGE_POSTGRES_URL \
    TEST_DATABASE_URL="${SERVER_URL}" \
    cargo test ${MP_TEST_SCOPE:---workspace} ${FEATURE_ARGS[@]+"${FEATURE_ARGS[@]}"} --no-fail-fast -- --exact "${skips[@]}" >"${LOG_DIR}/pass-a.log" 2>&1 || rc=$?
  grep -E "^test result" "${LOG_DIR}/pass-a.log" | awk '{p+=$4; f+=$6; i+=$8} END {print "[run-tests] pass A: passed " p ", failed " f ", ignored " i}' >&2
  grep -E "^test .* FAILED$" "${LOG_DIR}/pass-a.log" | sort -u >&2 || true
  return $rc
}

case "${MODE}" in
  pass-a) pass_a ;;
  pass-b) pass_b ;;
  all) ra=0; rb=0; pass_a || ra=$?; pass_b || rb=$?; log "exit: pass A=${ra} pass B=${rb}"; [[ $ra -eq 0 && $rb -eq 0 ]] ;;
  *) echo "usage: $0 [all|pass-a|pass-b]" >&2; exit 2 ;;
esac
