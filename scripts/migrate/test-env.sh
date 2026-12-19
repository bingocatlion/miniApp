#!/usr/bin/env bash
# Throwaway test services for the migrated Rust workspace (code migration S2).
#
#   scripts/migrate/test-env.sh run -- <command> [args...]   # start, export URLs, run command, ALWAYS tear down
#   eval "$(scripts/migrate/test-env.sh up)"                 # start PG17+pgvector, Redis 7, MinIO (+ NATS when MP_TEST_ENV_NATS=1); print exports
#   scripts/migrate/test-env.sh migrate                      # apply db/migrations/core/*/up.sql, then
#                                                            # db/migrations/im/*/up.sql when MP_TEST_ENV_MIGRATE_IM=1
#   scripts/migrate/test-env.sh down                         # remove the containers
#
# Example: scripts/migrate/test-env.sh run -- sh -c 'psql "$DATABASE_URL" -c "select 1" && redis-cli -u "$REDIS_URL" ping'
#
# Safety:
#  * Containers bind 127.0.0.1 on Docker-assigned random ports (`-p 127.0.0.1::5432`), so they never take a port
#    from developer services; the script additionally refuses ports reserved on this host for other local servers.
#  * Only containers named "${MP_TEST_ENV_ID}-{pg,redis,minio,nats,scylla,typesense,meilisearch}" and labelled mp.test-env=1 are ever removed. The script
#    never stops, restarts or connects to any other server.
#  * `run` uses a unique id per invocation (mp-tenv-<pid>-<rand>) unless MP_TEST_ENV_ID is set, so concurrent runs and
#    long-lived `up` environments (default id mp-mig) do not interfere. Teardown runs from an EXIT/INT/TERM trap.
#  * PostgreSQL uses tmpfs by default. MP_TEST_PG_STORAGE=volume uses a Docker data volume for disk I/O benchmarks.
#    Teardown removes the anonymous volume with its container.
# Inside `run`, scripts/migrate/test-env/ is prepended to PATH: it provides `psql`, `pg_isready` and `redis-cli`
# wrappers that execute inside the throwaway containers when the host lacks those clients.
# Environment: MP_TEST_ENV_ID, MP_TEST_PG_DB (default mp_platform), PG_IMAGE, REDIS_IMAGE, NATS_IMAGE, MP_TEST_ENV_NATS=0 (skip NATS), MP_TEST_ENV_MIGRATE=1
# (apply backend migrations before the command in `run`), MP_TEST_ENV_MIGRATE_IM=1 (`migrate` also applies the im group
# db/migrations/im after the core group, ADR-0007; f2 task 6.15), MP_TEST_ENV_SCYLLA=1 (also start a throwaway ScyllaDB for the
# optional `scylla-backend` feature, ADR-0022; SCYLLA_IMAGE overrides the image).
# MP_TEST_PG_STAT_STATEMENTS=1 preloads pg_stat_statements on the throwaway PostgreSQL server.
# ScyllaDB: the driver connects to the address the node advertises, so the node runs with broadcast-rpc-address
# 127.0.0.1 and native/shard-aware ports equal to two free host ports picked at start (published 1:1 on 127.0.0.1;
# no tmpfs, so contract tests may `docker stop/start` this container to simulate an outage);
# never the default 9042/19042, so a developer Scylla is never reached. Exports SCYLLA_CONTACT_POINTS, SCYLLA_KEYSPACE
# (keyspace mp_test, SimpleStrategy RF=1) and MP_TEST_ENV_SCYLLA_CONTAINER.
# MP_TEST_ENV_TYPESENSE=1 also starts a throwaway Typesense (optional `search-typesense` feature, f2 task 4.5;
# TYPESENSE_IMAGE overrides the image) and exports MP_TEST_TYPESENSE_URL / MP_TEST_TYPESENSE_API_KEY.
# MP_TEST_ENV_MEILISEARCH=1 starts a throwaway Meilisearch (optional `search-meilisearch` feature;
# MEILISEARCH_IMAGE overrides the image) and exports MP_TEST_MEILISEARCH_URL / MP_TEST_MEILISEARCH_API_KEY.
set -euo pipefail

PG_IMAGE="${PG_IMAGE:-pgvector/pgvector:pg17}"
REDIS_IMAGE="${REDIS_IMAGE:-redis:7}"
NATS_IMAGE="${NATS_IMAGE:-nats:2.10}"
SCYLLA_IMAGE="${SCYLLA_IMAGE:-scylladb/scylla:5.4}"
WITH_NATS="${MP_TEST_ENV_NATS:-0}"   # opt-in: NATS is an optional bus (mq-nats)
MINIO_IMAGE="${MINIO_IMAGE:-chainguard/minio:latest}"   # minio/minio left Docker Hub; same as deploy/local; set MINIO_IMAGE to pin a mirror
MINIO_USER="${MINIO_USER:-mp_test_only}"; MINIO_PASSWORD="${MINIO_PASSWORD:-mp_test_only_password}"   # throwaway credential, not a secret
WITH_SCYLLA="${MP_TEST_ENV_SCYLLA:-0}"
TYPESENSE_IMAGE="${TYPESENSE_IMAGE:-typesense/typesense:27.1}"
WITH_TYPESENSE="${MP_TEST_ENV_TYPESENSE:-0}"   # opt-in: search engine for the search-typesense feature
TYPESENSE_KEY="${TYPESENSE_KEY:-mp_test_only_typesense}"   # throwaway API key, not a secret
MEILISEARCH_IMAGE="${MEILISEARCH_IMAGE:-getmeili/meilisearch:v1.12.8}"
WITH_MEILISEARCH="${MP_TEST_ENV_MEILISEARCH:-0}"
MEILISEARCH_KEY="mp_test_only_meilisearch"   # throwaway API key; at least 16 bytes in production mode
PG_PASSWORD="${PG_PASSWORD:-mp_test_only}"   # throwaway container credential, not a secret
PG_DB="${MP_TEST_PG_DB:-mp_platform}"   # database name used by the platform (f2 task 1.2)
RESERVED_PORTS=" 5432 55432 15432 6379 6399 9000 9001 8848 9848 9092 9093 4222 9042 19042 29042 8108 7700 "
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
LABEL="mp.test-env=1"

log() { echo "[test-env] $*" >&2; }

# set_names <id>: derive container names from the environment id.
set_names() {
  ID="$1"; PG_NAME="${ID}-pg"; REDIS_NAME="${ID}-redis"; NATS_NAME="${ID}-nats"; SCYLLA_NAME="${ID}-scylla"; MINIO_NAME="${ID}-minio"
  TYPESENSE_NAME="${ID}-typesense"; MEILISEARCH_NAME="${ID}-meilisearch"
}

# free_port: print a currently unused, non-reserved loopback TCP port chosen by the OS.
free_port() {
  local p
  for _ in $(seq 1 20); do
    p="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()')"
    [[ "${RESERVED_PORTS}" == *" ${p} "* ]] || { echo "${p}"; return 0; }
  done
  log "no free port found"; exit 3
}

# start_scylla: run a single-node throwaway ScyllaDB (tmpfs, developer mode) and create keyspace mp_test.
start_scylla() {
  local cql shard
  cql="$(free_port)"; shard="$(free_port)"
  while [[ "${shard}" == "${cql}" ]]; do shard="$(free_port)"; done
  log "starting ${SCYLLA_IMAGE} as ${SCYLLA_NAME} on 127.0.0.1:${cql} (shard-aware ${shard})"
  docker run -d --name "${SCYLLA_NAME}" --label "${LABEL}" --label "mp.test-env.scylla-port=${cql}" \
    -p "127.0.0.1:${cql}:${cql}" -p "127.0.0.1:${shard}:${shard}" "${SCYLLA_IMAGE}" \
    --smp 1 --memory 750M --overprovisioned 1 --developer-mode 1 \
    --native-transport-port "${cql}" --native-shard-aware-transport-port "${shard}" \
    --rpc-address 0.0.0.0 --broadcast-rpc-address 127.0.0.1 >/dev/null
  # Scylla needs ~20-90s on Docker Desktop; poll cqlsh inside the container for up to 4 minutes.
  for _ in $(seq 1 240); do
    if docker exec "${SCYLLA_NAME}" cqlsh 127.0.0.1 "${cql}" -e 'SELECT release_version FROM system.local' >/dev/null 2>&1; then
      docker exec "${SCYLLA_NAME}" cqlsh 127.0.0.1 "${cql}" -e \
        "CREATE KEYSPACE IF NOT EXISTS mp_test WITH replication = {'class': 'SimpleStrategy', 'replication_factor': 1}" >/dev/null
      # Pre-provision the versioned CQL migrations (the contract tests assert they run against this schema).
      local m migrations
      migrations=$(sh "${ROOT}/scripts/migrate/scylla-migrations.sh" \
        "${ROOT}/crates/mp-server/scylla/migrations" "${ROOT}/crates/mp-im/scylla/migrations") || exit 1
      while IFS= read -r m; do
        docker exec -i "${SCYLLA_NAME}" cqlsh 127.0.0.1 "${cql}" -k mp_test < "${m}" >/dev/null \
          || { log "scylla migration failed: ${m#"${ROOT}"/}"; exit 1; }
      done <<< "${migrations}"
      docker exec "${SCYLLA_NAME}" cqlsh 127.0.0.1 "${cql}" -k mp_test -e \
        'SELECT ptype, v0, v1, v2, v3, v4, v5 FROM casbin_rule LIMIT 1' >/dev/null \
        || { log 'scylla migrations did not provision the host policy table'; exit 1; }
      return 0
    fi
    sleep 1
  done
  docker logs --tail 50 "${SCYLLA_NAME}" >&2 || true
  log "scylla did not become ready"; exit 1
}

# host_port <container> <internal-port>: host port Docker assigned to the container port.
host_port() {
  docker port "$1" "$2/tcp" | head -n1 | sed 's/.*://'
}

# check_port <service> <port>: abort when Docker handed out a port reserved for developer services.
check_port() {
  if [[ "${RESERVED_PORTS}" == *" $2 "* ]]; then
    log "refusing reserved port $2 for $1"; exit 3
  fi
}

# wait_ready <what> <command...>: poll a readiness command for up to 60s.
wait_ready() {
  local what="$1"; shift
  for _ in $(seq 1 120); do
    if "$@" >/dev/null 2>&1; then return 0; fi
    sleep 0.5
  done
  log "${what} did not become ready"; exit 1
}

# start_containers: run PG/Redis(/NATS) for the current ID and wait until they accept connections.
start_containers() {
  local pg_storage=()
  case "${MP_TEST_PG_STORAGE:-tmpfs}" in
    tmpfs) pg_storage=(--tmpfs /var/lib/postgresql/data) ;;
    volume) pg_storage=(--mount type=volume,destination=/var/lib/postgresql/data) ;;
    *) log 'MP_TEST_PG_STORAGE must be tmpfs or volume'; return 2 ;;
  esac
  log "starting ${PG_IMAGE} / ${REDIS_IMAGE}$([[ "${WITH_NATS}" == 1 ]] && echo " / ${NATS_IMAGE}") as ${ID}-*"
  set --
  if [[ "${MP_TEST_PG_STAT_STATEMENTS:-0}" == 1 ]]; then
    set -- postgres -c shared_preload_libraries=pg_stat_statements
  fi
  # POSTGRES_HOST_AUTH_METHOD=trust: avoids SCRAM (OpenSSL HMAC in libpq) on r2d2 background connects that race
  # process exit after OpenSSL atexit cleanup -- the cause of intermittent SIGSEGV at test-binary exit
  # (recorded defect D-S2-05). Throwaway, loopback-only container.
  docker run -d --name "${PG_NAME}" --label "${LABEL}" -e POSTGRES_PASSWORD="${PG_PASSWORD}" -e POSTGRES_DB="${PG_DB}" \
    -e POSTGRES_HOST_AUTH_METHOD=trust \
    -p 127.0.0.1::5432 "${pg_storage[@]}" "${PG_IMAGE}" "$@" >/dev/null
  docker run -d --name "${REDIS_NAME}" --label "${LABEL}" -p 127.0.0.1::6379 "${REDIS_IMAGE}" \
    redis-server --save '' --appendonly no >/dev/null
  docker run -d --name "${MINIO_NAME}" --label "${LABEL}" -p 127.0.0.1::9000 --tmpfs /data \
    -e MINIO_ROOT_USER="${MINIO_USER}" -e MINIO_ROOT_PASSWORD="${MINIO_PASSWORD}" "${MINIO_IMAGE}" server /data >/dev/null
  if [[ "${WITH_NATS}" == 1 ]]; then
    docker run -d --name "${NATS_NAME}" --label "${LABEL}" -p 127.0.0.1::4222 "${NATS_IMAGE}" -js >/dev/null
  fi
  if [[ "${WITH_TYPESENSE}" == 1 ]]; then
    docker run -d --name "${TYPESENSE_NAME}" --label "${LABEL}" -p 127.0.0.1::8108 --tmpfs /data "${TYPESENSE_IMAGE}" \
      --data-dir /data --api-key "${TYPESENSE_KEY}" >/dev/null
  fi
  if [[ "${WITH_MEILISEARCH}" == 1 ]]; then
    docker run -d --name "${MEILISEARCH_NAME}" --label "${LABEL}" -p 127.0.0.1::7700 --tmpfs /data \
      -e MEILI_ENV=production -e MEILI_MASTER_KEY="${MEILISEARCH_KEY}" -e MEILI_NO_ANALYTICS=true \
      -e MEILI_DB_PATH=/data/db "${MEILISEARCH_IMAGE}" >/dev/null
  fi
  # pg_isready over TCP inside the container: the entrypoint's temporary init server listens on the socket only,
  # so this waits for the final server.
  wait_ready postgres docker exec "${PG_NAME}" pg_isready -h 127.0.0.1 -U postgres -d "${PG_DB}"
  wait_ready redis docker exec "${REDIS_NAME}" redis-cli ping
  # Probe from the host: minimal images may ship neither curl nor mc.
  wait_ready minio curl -sf "http://127.0.0.1:$(host_port "${MINIO_NAME}" 9000)/minio/health/live"
  docker exec "${PG_NAME}" psql -h 127.0.0.1 -U postgres -d "${PG_DB}" -qc \
    'CREATE EXTENSION IF NOT EXISTS vector; CREATE EXTENSION IF NOT EXISTS pgcrypto;' >/dev/null
  if [[ "${WITH_TYPESENSE}" == 1 ]]; then
    local ts
    ts="$(host_port "${TYPESENSE_NAME}" 8108)"
    wait_ready typesense curl -sf "http://127.0.0.1:${ts}/health"
  fi
  if [[ "${WITH_MEILISEARCH}" == 1 ]]; then
    local meili
    meili="$(host_port "${MEILISEARCH_NAME}" 7700)"
    check_port meilisearch "${meili}"
    wait_ready meilisearch curl -sf --max-time 2 \
      -H "Authorization: Bearer ${MEILISEARCH_KEY}" "http://127.0.0.1:${meili}/indexes"
  fi
  if [[ "${WITH_SCYLLA}" == 1 ]]; then start_scylla; fi
}

# print_exports: emit `export` lines for the running environment on stdout.
print_exports() {
  local pg redis nats=""
  local minio
  pg="$(host_port "${PG_NAME}" 5432)"; redis="$(host_port "${REDIS_NAME}" 6379)"; minio="$(host_port "${MINIO_NAME}" 9000)"
  check_port postgres "$pg"; check_port redis "$redis"; check_port minio "$minio"
  if [[ "${WITH_NATS}" == 1 ]]; then nats="$(host_port "${NATS_NAME}" 4222)"; check_port nats "$nats"; fi
  # sslmode=disable: the throwaway server has no TLS.
  local url="postgres://postgres:${PG_PASSWORD}@127.0.0.1:${pg}/${PG_DB}?sslmode=disable"
  cat <<EOF
export DATABASE_URL='${url}'
export TEST_DATABASE_URL='${url}'
export PROTOCOL_STORAGE_POSTGRES_URL='${url}'
export UPDATES_POSTGRES_URL='${url}'
export REDIS_URL='redis://127.0.0.1:${redis}'
export MP_TEST_REDIS_URL='redis://127.0.0.1:${redis}'
export MP_TEST_ENV_ID='${ID}'
export MP_TEST_ENV_PG_CONTAINER='${PG_NAME}'
export MP_TEST_ENV_REDIS_CONTAINER='${REDIS_NAME}'
export MP_TEST_S3_ENDPOINT='http://127.0.0.1:${minio}'
export MP_TEST_S3_ACCESS_KEY='${MINIO_USER}'
export MP_TEST_S3_SECRET_KEY='${MINIO_PASSWORD}'
export MP_TEST_ENV_MINIO_CONTAINER='${MINIO_NAME}'
EOF
  [[ -n "${nats}" ]] && echo "export MP_TEST_NATS_URL='nats://127.0.0.1:${nats}'"
  if [[ "${WITH_TYPESENSE}" == 1 ]]; then
    local ts
    ts="$(host_port "${TYPESENSE_NAME}" 8108)"; check_port typesense "${ts}"
    echo "export MP_TEST_TYPESENSE_URL='http://127.0.0.1:${ts}'"
    echo "export MP_TEST_TYPESENSE_API_KEY='${TYPESENSE_KEY}'"
    log "ready: typesense 127.0.0.1:${ts}"
  fi
  if [[ "${WITH_MEILISEARCH}" == 1 ]]; then
    local meili
    meili="$(host_port "${MEILISEARCH_NAME}" 7700)"; check_port meilisearch "${meili}"
    echo "export MP_TEST_MEILISEARCH_URL='http://127.0.0.1:${meili}'"
    echo "export MP_TEST_MEILISEARCH_API_KEY='${MEILISEARCH_KEY}'"
    log "ready: meilisearch 127.0.0.1:${meili}"
  fi
  if [[ "${WITH_SCYLLA}" == 1 ]]; then
    local scylla
    scylla="$(docker inspect -f '{{index .Config.Labels "mp.test-env.scylla-port"}}' "${SCYLLA_NAME}")"
    check_port scylla "${scylla}"
    echo "export SCYLLA_CONTACT_POINTS='127.0.0.1:${scylla}'"
    echo "export SCYLLA_KEYSPACE='mp_test'"
    echo "export UPDATES_SCYLLA_CONTACT_POINTS='127.0.0.1:${scylla}'"
    echo "export UPDATES_SCYLLA_KEYSPACE='mp_test'"
    echo "export MP_TEST_ENV_SCYLLA_CONTAINER='${SCYLLA_NAME}'"
    log "ready: scylla 127.0.0.1:${scylla} (keyspace mp_test)"
  fi
  log "ready: postgres 127.0.0.1:${pg}, redis 127.0.0.1:${redis}, minio 127.0.0.1:${minio}$([[ -n "${nats}" ]] && echo ", nats 127.0.0.1:${nats}")"
}

# up: (re)create the environment for MP_TEST_ENV_ID (default mp-mig) and print exports.
up() {
  down_quiet
  start_containers
  print_exports
}

# apply_dir <dir>: apply every <dir>/*/up.sql in order to the throwaway database.
apply_dir() {
  local dir="$1" m mode sql
  local psql_args=(-h 127.0.0.1 -U postgres -d "${PG_DB}" -v ON_ERROR_STOP=1 -q)
  log "applying $(ls -d "${dir}"/*/ | wc -l | tr -d ' ') migrations from ${dir#"${ROOT}"/}"
  for m in $(ls -d "${dir}"/*/ | sort); do
    [[ -f "${m}up.sql" ]] || continue
    mode=transactional
    if [[ -f "${m}metadata.toml" ]]; then
      mode="$(node "${ROOT}/scripts/migrate/transaction-mode.mjs" "${m}up.sql")" || return 1
    fi
    if [[ "${mode}" == standalone ]]; then
      sql="$(cat "${m}up.sql")" || return 1
      docker exec "${PG_NAME}" psql "${psql_args[@]}" -c "${sql}" >/dev/null \
        || { log "migration failed: $(basename "$m")"; return 1; }
    else
      docker exec -i "${PG_NAME}" psql "${psql_args[@]}" -1 -f - < "${m}up.sql" >/dev/null \
        || { log "migration failed: $(basename "$m")"; return 1; }
    fi
  done
}

# migrate: apply db/migrations/core, then (MP_TEST_ENV_MIGRATE_IM=1) the im group db/migrations/im (ADR-0007,
# f2 task 6.15). The im group only runs on top of the core group. Roles / RLS (db/roles.sql, db/rls.sql)
# follow, as `mp-migrate up` applies them; tests connect as the superuser, which bypasses RLS.
migrate() {
  apply_dir "${ROOT}/db/migrations/core"
  if [[ "${MP_TEST_ENV_MIGRATE_IM:-0}" == 1 ]]; then
    apply_dir "${ROOT}/db/migrations/im"
    # Same default as the ab_im_app / ab_im_worker roles (db/roles.sql, ADR-0007): IM code names ab_im tables
    # unqualified, and tests connect as the superuser.
    docker exec "${PG_NAME}" psql -h 127.0.0.1 -U postgres -d "${PG_DB}" -v ON_ERROR_STOP=1 -q \
      -c "ALTER DATABASE \"${PG_DB}\" SET search_path = ab_im, public" >/dev/null
  fi
  # Roles and RLS policies, in the order `mp-migrate up` applies them after the migrations.
  for f in roles.sql rls.sql; do
    docker exec -i "${PG_NAME}" psql -h 127.0.0.1 -U postgres -d "${PG_DB}" -v ON_ERROR_STOP=1 --single-transaction -q \
      < "${ROOT}/db/${f}" >/dev/null || { log "failed: db/${f}"; exit 1; }
  done
  log "migrations applied"
}

# down_quiet: remove only labelled containers from this environment, using their immutable IDs.
# -v also removes the anonymous volumes the redis / scylla images declare (otherwise one leaks per run).
down_quiet() {
  local inspected id
  local owned=()
  # Inspect can return existing IDs even when some optional containers are absent.
  inspected="$(docker inspect --type container --format '{{if eq (index .Config.Labels "mp.test-env") "1"}}{{.Id}}{{end}}' \
    "${PG_NAME}" "${REDIS_NAME}" "${NATS_NAME}" "${SCYLLA_NAME}" "${MINIO_NAME}" "${TYPESENSE_NAME}" "${MEILISEARCH_NAME}" 2>/dev/null)" || true
  while IFS= read -r id; do
    if [[ -n "${id}" ]]; then owned+=("${id}"); fi
  done <<< "${inspected}"
  if [[ "${#owned[@]}" -gt 0 ]]; then docker rm -f -v "${owned[@]}" >/dev/null 2>&1 || true; fi
}
# down: remove this environment's containers and report.
down() { down_quiet; log "removed ${ID}-* containers"; }

# A targeted cache test does not need the PostgreSQL, object-store or MQ fixtures.
cache_contract_only() {
  [[ "${1:-}" == cargo && "${2:-}" == test ]] || return 1
  shift 2
  local arg expected_test=0 found=0
  for arg in "$@"; do
    if [[ "${expected_test}" == 1 ]]; then
      [[ "${arg}" == cache_contract_test ]] || return 1
      expected_test=0
      found=1
      continue
    fi
    case "${arg}" in
      --test) expected_test=1 ;;
      --test=cache_contract_test) found=1 ;;
      --test=*|--tests|--lib|--workspace|--all-targets|--bins|--examples|--benches|--doc) return 1 ;;
    esac
  done
  [[ "${found}" == 1 && "${expected_test}" == 0 ]]
}

# run -- cmd...: isolated environment for one command; exit status is the command's; teardown always runs.
run() {
  [[ "${1:-}" == "--" ]] && shift
  [[ $# -gt 0 ]] || { echo "usage: $0 run -- <command> [args...]" >&2; exit 2; }
  if cache_contract_only "$@"; then
    local server="${MP_TEST_ENV_REDIS_SERVER:-redis-server}"
    if [[ "${MP_TEST_ENV_REDIS_TOPOLOGY_DOCKER:-0}" != 1 ]] && command -v "${server}" >/dev/null && command -v redis-cli >/dev/null; then
      exec python3 "${ROOT}/scripts/migrate/redis-topology-fixture.py" --server "${server}" -- "$@"
    fi
    exec python3 "${ROOT}/scripts/migrate/redis-topology-fixture.py" --docker-image "${REDIS_IMAGE}" -- "$@"
  fi
  CHILD=""
  trap 'rc=$?; [[ -n "${CHILD}" ]] && kill "${CHILD}" 2>/dev/null; down_quiet; log "torn down ${ID}-*"; exit $rc' EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  start_containers
  eval "$(print_exports)"
  [[ "${MP_TEST_ENV_MIGRATE:-0}" == 1 ]] && migrate
  # libpq defaults so a bare `psql` reaches the throwaway database too.
  export PGHOST=127.0.0.1 PGUSER=postgres PGPASSWORD="${PG_PASSWORD}" PGDATABASE="${PG_DB}"
  PGPORT="$(host_port "${PG_NAME}" 5432)"; export PGPORT
  export PATH="${ROOT}/scripts/migrate/test-env:${PATH}"
  # The shared cache contract needs a real Sentinel and all cluster primaries.
  local arg
  for arg in "$@"; do
    case "${arg}" in
      cache_contract_test|--test=cache_contract_test)
        set -- python3 "${ROOT}/scripts/migrate/redis-topology-fixture.py" --docker-image "${REDIS_IMAGE}" -- "$@"
        break
        ;;
    esac
  done
  log "running: $*"
  # Run in the background and wait, so INT/TERM reach the trap immediately (bash defers traps during a foreground
  # child); the EXIT trap then stops the child and removes the containers.
  set +e
  "$@" <&0 &
  CHILD=$!
  wait "${CHILD}"
  local rc=$?
  CHILD=""
  set -e
  log "command exited with ${rc}"
  return "${rc}"
}

CMD="${1:-}"
[[ $# -gt 0 ]] && shift
case "${CMD}" in
  run) set_names "${MP_TEST_ENV_ID:-mp-tenv-$$-${RANDOM}}"; run "$@" ;;
  up) set_names "${MP_TEST_ENV_ID:-mp-mig}"; up ;;
  migrate) set_names "${MP_TEST_ENV_ID:-mp-mig}"; migrate ;;
  down) set_names "${MP_TEST_ENV_ID:-mp-mig}"; down ;;
  *) echo "usage: $0 run -- <command...> | up | migrate | down" >&2; exit 2 ;;
esac
