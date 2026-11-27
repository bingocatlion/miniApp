# deploy/ — local development and ops stacks

| Directory | What | Run |
|---|---|---|
| `local/` | PostgreSQL 17 + pgvector, Redis 7 (optional 3-node Redis Cluster), MinIO + buckets, optional ClickHouse | `docker compose -f deploy/local/docker-compose.yml up -d` |
| `observability/` | OTel Collector, Prometheus, Grafana, Tempo, Loki, Promtail, exporters (optional Quickwit) | see [observability/README.md](observability/README.md) |

`scripts/migrate/test-env.sh run -- <cmd>` provides throwaway containers for automated tests. The ClickHouse contract can also run against an isolated local analytics instance.

## Local stack (`deploy/local`)

```sh
docker compose -f deploy/local/docker-compose.yml up -d --wait            # postgres, redis, minio (+ minio-init)
docker compose -f deploy/local/docker-compose.yml --profile redis-cluster up -d --wait
docker compose -f deploy/local/docker-compose.yml down                    # keep data; `down -v` wipes volumes
```

Connection settings for an ab-server process on the host (default values):

```sh
export DATABASE_URL='postgres://agent_base:local_dev_only@127.0.0.1:25432/agent_base?sslmode=disable'
export REDIS_URL='redis://127.0.0.1:26379'
export REDIS_CLUSTER_URL='redis://127.0.0.1:27001'      # profile redis-cluster; seeds 27001,27002,27003
export S3_ENDPOINT='http://127.0.0.1:29000'              # MinIO; console http://127.0.0.1:29001
```

The first start of the PostgreSQL volume runs `local/postgres/init/01-extensions.sql` (`vector`, `pgcrypto`).
`minio-init` creates the buckets in `MINIO_BUCKETS` (default `ab-media ab-exports`).

### Agent Base database journey (AB-P0-07)

```sh
scripts/local/ab-db.sh up       # postgres+redis+minio → ab-migrate bootstrap-local → up (as ab_migrator) → check → Redis/MinIO health
scripts/local/ab-db.sh status   # gate, applied/pending, ab_ roles, RLS tables
scripts/local/ab-db.sh reset    # drop and rebuild agent_base_ab only
scripts/local/ab-db.sh down     # stop (data kept)
```

Agent Base uses its own database `agent_base_ab` (login `ab_migrate_local`, objects owned by `ab_migrator`). It never
uses the `agent_base` database of the migrated backend. `scripts/local/ab-db-journey-test.sh` runs the same journey on a
throwaway project with random ports and checks that no other container or volume changed. Design:
[migration-runner.md](../docs/agent-base/detailed-design/db/migration-runner.md).

### Host ports

All ports bind `127.0.0.1` only and default to 2xxxx ports, because 5432, 55432, 15432, 6379, 6399, 9000, 9001,
8848 and 9092 are already used by other local servers on developer machines. Override any of them via environment
or a `deploy/local/.env` file (not committed):

| Variable | Default | Service |
|---|---|---|
| `POSTGRES_PORT` | 25432 | PostgreSQL 17 + pgvector |
| `REDIS_PORT` | 26379 | Redis 7 |
| `REDIS_CLUSTER_PORT_1..3` | 27001..27003 | Redis Cluster nodes (host port = container port, required for cluster redirects) |
| `MINIO_PORT` / `MINIO_CONSOLE_PORT` | 29000 / 29001 | MinIO API / console |
| `TYPESENSE_PORT` | 28108 | Typesense `search` profile |
| `CLICKHOUSE_HTTP_PORT` / `CLICKHOUSE_NATIVE_PORT` | 28123 / 29009 | ClickHouse `analytics` profile |
| `NATS_PORT` | 24222 | NATS `im` profile |
| `AB_LOCAL_PROJECT` | ab-local | compose project name (use another value for a second, parallel stack) |

Other variables: `POSTGRES_DB/USER/PASSWORD`, `MINIO_ROOT_USER/PASSWORD`, `MINIO_TAG`, `MINIO_MC_TAG`, `MINIO_BUCKETS`.
All defaults are local-development placeholders, never real credentials.

For the PostgreSQL and Redis dependencies, NATS and IM host enrollment, follow the [local IM runbook](../docs/detailed-design/ops/deployment.md#21-本地开通-im-宿主与凭据).

### Typesense search profile

Start the optional search engine and run the single-engine contract.

```sh
docker compose -f deploy/local/docker-compose.yml --profile search up -d typesense
typesense_url="http://127.0.0.1:${TYPESENSE_PORT:-28108}"
typesense_api_key="${TYPESENSE_API_KEY:-mp_local_only_typesense}"
curl -fsS --max-time 2 --retry 30 --retry-delay 1 --retry-connrefused "$typesense_url/health"
MP_TEST_TYPESENSE_URL="$typesense_url" MP_TEST_TYPESENSE_API_KEY="$typesense_api_key" \
  cargo test --locked -p mp-server --features search-typesense --test search_engine_contract_test
```

To point `mp-server` at this instance, use `SEARCH_ENGINE=typesense` and pass the same endpoint and key as `SEARCH_URL` and `SEARCH_API_KEY`. With a worker role, use the local Redis at `REDIS_URL=redis://127.0.0.1:26379` for tombstones. The profile pins Typesense 27.1 and keeps the index files in the `typesense_data` volume. Set `TYPESENSE_IMAGE` to use a different local image.

Run the dual-engine and projection-worker contracts with disposable Typesense and Meilisearch containers.

```sh
MP_TEST_ENV_TYPESENSE=1 MP_TEST_ENV_MEILISEARCH=1 scripts/migrate/test-env.sh run -- \
  cargo test --locked -p mp-server --features search-typesense,search-meilisearch \
  --test search_engine_contract_test --test search_indexer_contract_test
```

The fixture checks Meilisearch with its own test key and removes both engine containers when the command exits. `MEILISEARCH_IMAGE` overrides the default Meilisearch v1.12.8 image.

### ClickHouse analytics profile

Start the profile and wait for its SQL health check before running the standalone contract.

```sh
docker compose -f deploy/local/docker-compose.yml --profile analytics up -d --wait clickhouse
MP_TEST_CLICKHOUSE_URL=http://127.0.0.1:28123 MP_TEST_CLICKHOUSE_USER=mp_analytics \
  MP_TEST_CLICKHOUSE_PASSWORD=local_dev_only cargo test -p mp-server \
  --features analytics-clickhouse --test analytics_clickhouse_schema_test
```

Use `CLICKHOUSE_TAG`, `CLICKHOUSE_DATABASE`, `CLICKHOUSE_USER` and `CLICKHOUSE_PASSWORD` to configure the local image and initial database. The contract creates a temporary database in this loopback test instance and removes it after successful assertions.

### Redis Cluster profile

Three masters (no replicas) share one network namespace and announce `127.0.0.1`, so a cluster-aware client on the
host follows MOVED/ASK redirects to the published ports. Other containers cannot use this cluster (they would
resolve 127.0.0.1 to themselves); production topology is in `docs/agent-base/detailed-design/ops/environments.md` §8.
