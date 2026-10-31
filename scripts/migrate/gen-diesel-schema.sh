#!/usr/bin/env bash
# Regenerate crates/mp-server/src/schema.rs and schema_im.rs from db/migrations (f2 task 6.15).
#
#   scripts/migrate/gen-diesel-schema.sh
#
# Starts a throwaway PostgreSQL (scripts/migrate/test-env.sh), applies db/migrations/core and db/migrations/im,
# runs `diesel print-schema` per schema (public, ab_im, mp_*), then assembles the two files with
# scripts/migrate/gen-diesel-schema.mjs. Needs the diesel CLI with the postgres backend
# (`cargo install diesel_cli --no-default-features --features postgres`).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
DIESEL="${DIESEL:-$(command -v diesel || echo "${HOME}/.cargo/bin/diesel")}"
[[ -x "${DIESEL}" ]] || { echo "diesel CLI not found (set DIESEL=...)" >&2; exit 1; }

if [[ "${1:-}" != "--inside" ]]; then
  OUT="$(mktemp -d)"
  trap 'rm -rf "${OUT}"' EXIT
  MP_TEST_ENV_MIGRATE=1 MP_TEST_ENV_MIGRATE_IM=1 \
    "${ROOT}/scripts/migrate/test-env.sh" run -- "${BASH_SOURCE[0]}" --inside "${OUT}"
  node "${ROOT}/scripts/migrate/gen-diesel-schema.mjs" "${OUT}"
  exit 0
fi

# --inside <out>: runs within test-env (DATABASE_URL points at the migrated throwaway database).
out="$2"
schemas="public $(psql "${DATABASE_URL}" -Atc "select nspname from pg_namespace where nspname like 'mp\_%' or nspname = 'ab_im' order by 1")"
for s in ${schemas}; do
  # Partition children (`<parent>_pYYYYMM` / `_pYYYYMMDD`) change with the date; only parents are mapped.
  # ab_im.dialogs has no primary key; its table! is hand-written in the generator.
  except=('.*_p[0-9]{6,8}$')
  [[ "${s}" == ab_im ]] && except+=('^dialogs$')
  (cd /tmp && "${DIESEL}" print-schema --database-url "${DATABASE_URL}" --schema "${s}" \
    --custom-type-derives diesel::query_builder::QueryId --except-tables "${except[@]}") > "${out}/${s}.rs"
done
