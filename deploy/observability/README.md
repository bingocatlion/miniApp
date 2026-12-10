# Observability stack (local)

Migrated from UakWeb `backend/docker-compose.observability.yml` (code migration S2). Configuration is the backend's
own: `crates/mp-server/config/{prometheus,monitoring,grafana/dashboards,tempo,loki,promtail,blackbox}` are mounted
as-is. `config/` here holds deploy copies where the stack needed a change (each file names its source in line 1).

## Run

```sh
# 1. datastores the exporters scrape (PostgreSQL 17 + pgvector, Redis): see ../README.md
docker compose -f deploy/local/docker-compose.yml up -d --wait
# 2. observability
docker compose -f deploy/observability/docker-compose.yml up -d
# optional Quickwit log search (collector + Grafana switch to the Quickwit-enabled configs)
OTEL_COLLECTOR_CONFIG=./config/otel/collector.quickwit.yml \
GRAFANA_DATASOURCES_DIR=./config/grafana/datasources/quickwit \
GRAFANA_INSTALL_PLUGINS=quickwit-quickwit-datasource \
  docker compose -f deploy/observability/docker-compose.yml --profile quickwit up -d
# stop (add -v to drop TSDB/log/trace volumes)
docker compose -f deploy/observability/docker-compose.yml down
```

Point the backend at the collector: `OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4317`. File logs matching
`backend*` in `OBS_BACKEND_LOG_DIR` (default `target/logs` at the repo root) are also tailed by the collector and
promtail. Prometheus scrapes the backend at `host.docker.internal:8080/metrics`; edit
`config/prometheus/prometheus.yml` if mp-server exposes metrics elsewhere. The platform alert rules,
IM compatibility alerts, and SLO recordings load through the same Prometheus configuration.

Run `node --test scripts/ci/observability-compose.test.mjs` from the repository root to check the
resolved Compose configuration and its rule mounts before starting containers.

## Endpoints (all bound to 127.0.0.1, overridable)

| Service | URL | Variable |
|---|---|---|
| Grafana (admin / `GRAFANA_ADMIN_PASSWORD`, default `local_dev_only`) | http://127.0.0.1:23000 | `GRAFANA_PORT` |
| Prometheus | http://127.0.0.1:29090 | `PROMETHEUS_PORT` |
| OTLP gRPC / HTTP | 127.0.0.1:4317 / 4318 | `OTEL_GRPC_PORT` / `OTEL_HTTP_PORT` |
| Collector self-metrics / Prometheus exporter | :28888 / :28889 | `OTEL_METRICS_PORT` / `OTEL_PROMETHEUS_EXPORTER_PORT` |
| Tempo / Loki | :23200 / :23100 | `TEMPO_PORT` / `LOKI_PORT` |
| node-exporter / cAdvisor / blackbox | :29100 / :28080 / :29115 | `NODE_EXPORTER_PORT` / `CADVISOR_PORT` / `BLACKBOX_EXPORTER_PORT` |
| redis-exporter / postgres-exporter | :29121 / :29187 | `REDIS_EXPORTER_PORT` / `POSTGRES_EXPORTER_PORT` |
| Quickwit (profile) | :27280 / :27281 | `QUICKWIT_HTTP_PORT` / `QUICKWIT_GRPC_PORT` |

Exporter targets: `REDIS_EXPORTER_ADDR` (default `redis://host.docker.internal:26379`) and `POSTGRES_EXPORTER_DSN`
(default the deploy/local PostgreSQL 17 on 25432). Change them together with deploy/local's `REDIS_PORT` /
`POSTGRES_PORT`.

The PostgreSQL exporter loads `config/postgres-exporter/replication.yml`. For a synchronous standby, scrape a dedicated exporter with the same query configuration and label its target `replication_role="sync"`. Use a database monitoring login with `pg_monitor` so the exporter can read the WAL receiver status.

## Changes vs. UakWeb

- PostgreSQL target is PostgreSQL 17 (`pgvector/pgvector:pg17` from deploy/local); the duplicate postgres/redis
  services were removed from this file — the exporters scrape deploy/local through `host.docker.internal`
  (`extra_hosts: host-gateway` makes this work on Linux too).
- Removed: mysql, mysql-exporter, mongodb, mongodb-exporter, rabbitmq (PostgreSQL-only; MQ trimmed).
- Quickwit is opt-in (`--profile quickwit`); the default collector config no longer exports logs to it and the
  default Grafana datasources omit the Quickwit plugin datasource, so the base stack starts without errors.
- Host ports bound to 127.0.0.1 and moved off common ports (3000, 9090, 8080, ...); no fixed `container_name`, so
  `OBS_PROJECT=<name>` runs a second stack in parallel.
- Labels: `service.namespace=agent-base`, Prometheus `cluster=agent-base-local`, Grafana folders "Agent Base Backend".
- On Docker Desktop (macOS/Windows) node-exporter and cAdvisor observe the Docker VM, not the host.
