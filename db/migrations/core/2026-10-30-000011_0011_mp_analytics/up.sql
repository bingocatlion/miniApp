-- 0011_mp_analytics (db/schema.md §11, §13; ADR-0002: PK (id, created_at), dedup unique (dedup_key, created_at),
-- monthly partitions).
CREATE SCHEMA mp_analytics;
CREATE TABLE mp_analytics.analytics_outbox (id bigserial, tenant_id uuid NOT NULL, event text NOT NULL, ts timestamptz NOT NULL,
  payload jsonb NOT NULL, dedup_key text, created_at timestamptz NOT NULL DEFAULT now(), flushed_at timestamptz,
  PRIMARY KEY (id, created_at)) PARTITION BY RANGE (created_at);
CREATE UNIQUE INDEX ux_analytics_dedup ON mp_analytics.analytics_outbox(dedup_key, created_at) WHERE dedup_key IS NOT NULL;
CREATE INDEX ix_analytics_pending ON mp_analytics.analytics_outbox(flushed_at) WHERE flushed_at IS NULL;
SELECT mp_platform.ensure_month_partitions('mp_analytics.analytics_outbox', 3);
-- active_backend, dual_write_until, last_flush_id
CREATE TABLE mp_analytics.backend_state (key text PRIMARY KEY, value jsonb NOT NULL, updated_at timestamptz NOT NULL DEFAULT now());
-- dashboard cache; miniapp_id / host_app_id are primary key columns, so PostgreSQL makes them NOT NULL
CREATE TABLE mp_analytics.daily_snapshot (tenant_id uuid NOT NULL, miniapp_id uuid, host_app_id uuid, day date NOT NULL, metrics jsonb NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (tenant_id, day, miniapp_id, host_app_id));
SELECT mp_platform.install_touch_triggers('mp_analytics');
