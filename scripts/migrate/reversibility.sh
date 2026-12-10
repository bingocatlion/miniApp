#!/usr/bin/env bash
# Full-chain reversibility check (f2 task 6.13, ops/cicd-and-migrations.md §6.2, spec "迁移可逆性验证").
#
#   scripts/migrate/test-env.sh run -- scripts/migrate/reversibility.sh
#   MP_MIGRATION_SET=core,im  ...    # also the im set
#   MP_PREV_RELEASE_REF=<git ref>    # first apply that ref's migrations (previous release snapshot), then this tree's
#
# On a scratch database (dropped at the end) of the throwaway server in DATABASE_URL (superuser):
#   [snapshot] previous release migrations, roles and RLS, when MP_PREV_RELEASE_REF names one
#   up (every migration in order, as mp_migrator, honoring Diesel transaction mode) → roles.sql + rls.sql twice
#   (`\dp` and pg_policies must be identical) → down of every migration in reverse order, skipping the ones listed in
#   db/migrations.lock.json `irreversible` (reported) → up again → roles.sql + rls.sql → the schema fingerprint must
#   equal the one after the first up.
# Never runs against anything but the DATABASE_URL server of scripts/migrate/test-env.sh (refuses non-loopback hosts).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SET="${MP_MIGRATION_SET:-core}"
: "${DATABASE_URL:?run through scripts/migrate/test-env.sh run -- ...}"
case "${DATABASE_URL}" in
  postgres://*@127.0.0.1:*|postgresql://*@127.0.0.1:*|postgres://*@localhost:*|postgresql://*@localhost:*) ;;
  *) echo "reversibility: refusing a non-loopback DATABASE_URL" >&2; exit 2 ;;
esac
DB="mp_rev_$$"
BASE="${DATABASE_URL%/*}"; QUERY=""; [[ "${DATABASE_URL}" == *\?* ]] && QUERY="?${DATABASE_URL#*\?}"
URL="${BASE}/${DB}${QUERY}"
WORK="$(mktemp -d)"
log() { echo "[reversibility] $*" >&2; }
admin() { psql "${DATABASE_URL}" -qAt -v ON_ERROR_STOP=1 -c "$1"; }
db_created=false
cleanup() {
  if [[ "${db_created}" == true ]]; then
    admin "DROP DATABASE IF EXISTS ${DB} WITH (FORCE)" >/dev/null 2>&1 || true
  fi
  rm -rf "${WORK}"
}
trap cleanup EXIT

# migrations <migrations dir>: print "<set>/<dir>" of the selected sets, in version order.
migrations() {
  local s d
  for s in ${SET//,/ }; do
    for d in "$1/${s}"/*/; do
      [[ -d "${d}" ]] || continue
      d="${d%/}"; echo "${s}/${d##*/}"
    done
  done | sort -t/ -k2
}

# A previously applied migration must carry the same SQL and Diesel metadata in both trees.
validate_snapshot() {
  local snapshot="$1" migration file previous current
  while IFS= read -r migration; do
    if [[ ! -f "${snapshot}/${migration}/up.sql" ]]; then
      log "snapshot migration has no up.sql: ${migration}"
      return 2
    fi
    for file in up.sql down.sql metadata.toml; do
      previous="${snapshot}/${migration}/${file}"
      current="${ROOT}/db/migrations/${migration}/${file}"
      if [[ -e "${previous}" || -e "${current}" ]] && ! cmp -s "${previous}" "${current}"; then
        log "snapshot migration differs: ${migration}/${file}"
        return 2
      fi
    done
  done < <(migrations "${snapshot}")
}

SNAPSHOT_COMMIT=""
if [[ -n "${MP_PREV_RELEASE_REF:-}" ]]; then
  if ! SNAPSHOT_COMMIT="$(git -C "${ROOT}" rev-parse --verify --quiet --end-of-options "${MP_PREV_RELEASE_REF}^{commit}")"; then
    log "previous release ref not found: ${MP_PREV_RELEASE_REF}"
    exit 2
  fi
  mkdir -p "${WORK}/prev"
  if ! git -C "${ROOT}" archive "${SNAPSHOT_COMMIT}" db/migrations db/roles.sql db/rls.sql 2>/dev/null \
    | tar -x -C "${WORK}/prev" 2>/dev/null || [[ ! -d "${WORK}/prev/db/migrations/core" ]]; then
    log "cannot load migrations, roles and RLS from previous release ${MP_PREV_RELEASE_REF}"
    exit 2
  fi
  validate_snapshot "${WORK}/prev/db/migrations"
fi

admin "DO \$\$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'mp_migrator') THEN CREATE ROLE mp_migrator NOLOGIN CREATEROLE; END IF; END \$\$" >/dev/null
admin "CREATE DATABASE ${DB} OWNER mp_migrator" >/dev/null
db_created=true

# as_migrator <file>: apply one SQL file as mp_migrator with the same transaction mode as Diesel.
as_migrator() {
  local mode=transactional sql
  if [[ -f "$(dirname "$1")/metadata.toml" ]]; then
    mode="$(node "${ROOT}/scripts/migrate/transaction-mode.mjs" "$1")" || return 1
  fi
  if [[ "${mode}" == standalone ]]; then
    # Send the whole file as one batch, like Diesel. SET ROLE is a separate batch on the same session.
    sql="$(cat "$1")" || return 1
    psql "${URL}" -q -v ON_ERROR_STOP=1 -c 'SET ROLE mp_migrator; SET client_min_messages = warning;' \
      -c "${sql}" >/dev/null
  else
    { echo 'SET ROLE mp_migrator; SET client_min_messages = warning;'; cat "$1"; } \
      | psql "${URL}" -1 -q -v ON_ERROR_STOP=1 -f - >/dev/null
  fi
}

fingerprint() {
  psql "${URL}" -qAt -v ON_ERROR_STOP=1 <<'SQL'
WITH s AS (SELECT oid, nspname FROM pg_namespace WHERE nspname LIKE 'mp\_%' OR nspname IN ('public', 'ab_im'))
SELECT 'col ' || s.nspname || '.' || c.relname || '.' || a.attname || ' ' || format_type(a.atttypid, a.atttypmod)
       || CASE WHEN a.attnotnull THEN ' NN' ELSE '' END || coalesce(' D ' || pg_get_expr(d.adbin, d.adrelid), '')
  FROM pg_class c JOIN s ON s.oid = c.relnamespace JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
  LEFT JOIN pg_attrdef d ON d.adrelid = c.oid AND d.adnum = a.attnum WHERE c.relkind IN ('r', 'p', 'v', 'm')
UNION ALL SELECT 'con ' || s.nspname || '.' || r.relname || ' ' || k.conname || ' ' || pg_get_constraintdef(k.oid)
  FROM pg_constraint k JOIN pg_class r ON r.oid = k.conrelid JOIN s ON s.oid = r.relnamespace
UNION ALL SELECT 'idx ' || schemaname || ' ' || indexdef FROM pg_indexes WHERE schemaname IN (SELECT nspname FROM s)
UNION ALL SELECT 'pol ' || concat_ws('|', schemaname, tablename, policyname, roles::text, cmd, qual, with_check) FROM pg_policies
UNION ALL SELECT 'trg ' || t.tgrelid::regclass || ' ' || t.tgname FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN s ON s.oid = c.relnamespace WHERE NOT t.tgisinternal
UNION ALL SELECT 'fn ' || p.oid::regprocedure FROM pg_proc p JOIN s ON s.oid = p.pronamespace WHERE p.prokind IN ('f', 'p')
UNION ALL SELECT 'seq ' || s.nspname || '.' || c.relname FROM pg_class c JOIN s ON s.oid = c.relnamespace WHERE c.relkind = 'S'
UNION ALL SELECT 'acl ' || s.nspname || '.' || c.relname || ' ' || CASE WHEN c.relacl IS NULL THEN '' ELSE ARRAY(
    SELECT entry FROM unnest(c.relacl) AS acl(entry) ORDER BY entry::text COLLATE "C"
  )::text END || ' rls=' || c.relrowsecurity
  FROM pg_class c JOIN s ON s.oid = c.relnamespace WHERE c.relkind IN ('r', 'p', 'S')
ORDER BY 1
SQL
}

roles_and_rls() {
  local schema_dir="${1:-${ROOT}/db}"
  as_migrator "${schema_dir}/roles.sql"
  as_migrator "${schema_dir}/rls.sql"
}

APPLIED="${WORK}/applied"; : > "${APPLIED}"   # "<set>/<dir>" lines (bash 3 compatible: no associative arrays)
up_tree() { # up_tree <migrations dir> <label>
  local m n=0
  while read -r m; do
    grep -qxF "${m}" "${APPLIED}" && continue
    as_migrator "$1/${m}/up.sql" || { log "up FAILED: ${m} ($2)"; exit 1; }
    echo "${m}" >> "${APPLIED}"; n=$((n + 1))
  done < <(migrations "$1")
  log "up ($2): ${n} migrations"
}

if [[ -n "${SNAPSHOT_COMMIT}" ]]; then
  up_tree "${WORK}/prev/db/migrations" "snapshot ${MP_PREV_RELEASE_REF} (${SNAPSHOT_COMMIT:0:12})"
  roles_and_rls "${WORK}/prev/db"
  log "snapshot roles.sql + rls.sql applied"
else
  log "MP_PREV_RELEASE_REF unset: previous-release snapshot step skipped"
fi

up_tree "${ROOT}/db/migrations" "set ${SET}"
roles_and_rls
psql "${URL}" -qAt -c '\dp *.*' > "${WORK}/dp1"; psql "${URL}" -qAt -c 'SELECT * FROM pg_policies ORDER BY 1,2,3' > "${WORK}/pol1"
roles_and_rls
psql "${URL}" -qAt -c '\dp *.*' > "${WORK}/dp2"; psql "${URL}" -qAt -c 'SELECT * FROM pg_policies ORDER BY 1,2,3' > "${WORK}/pol2"
cmp -s "${WORK}/dp1" "${WORK}/dp2" && cmp -s "${WORK}/pol1" "${WORK}/pol2" \
  || { log "roles.sql / rls.sql are not idempotent"; diff "${WORK}/dp1" "${WORK}/dp2" | head -20 >&2; exit 1; }
log "roles.sql + rls.sql twice: \\dp and pg_policies identical"
fingerprint > "${WORK}/fp1"

IRREVERSIBLE="$(node -e 'const l=require(process.argv[1]); console.log((l.irreversible||[]).join("\n"))' "${ROOT}/db/migrations.lock.json")"
skipped=()
while read -r m; do
  if grep -qxF "${m}" <<<"${IRREVERSIBLE}" || [[ ! -f "${ROOT}/db/migrations/${m}/down.sql" ]]; then
    skipped+=("${m}"); continue
  fi
  as_migrator "${ROOT}/db/migrations/${m}/down.sql" || { log "down FAILED: ${m}"; exit 1; }
  grep -vxF "${m}" "${APPLIED}" > "${APPLIED}.tmp" || true; mv "${APPLIED}.tmp" "${APPLIED}"
done < <(migrations "${ROOT}/db/migrations" | sort -r -t/ -k2)
log "down: all reversible migrations reverted; skipped irreversible: ${skipped[*]:-none}"

up_tree "${ROOT}/db/migrations" "set ${SET}, again"
roles_and_rls
fingerprint > "${WORK}/fp2"
if ! cmp -s "${WORK}/fp1" "${WORK}/fp2"; then
  log "schema after up → down → up differs from the first up:"; diff "${WORK}/fp1" "${WORK}/fp2" | head -40 >&2; exit 1
fi
log "ok: up → down → up reproduces the schema ($(wc -l < "${WORK}/fp1" | tr -d ' ') fingerprint lines)"
