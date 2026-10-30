-- 0010_mp_search (db/schema.md §11).
CREATE SCHEMA mp_search;
CREATE TABLE mp_search.search_outbox (id bigserial PRIMARY KEY, tenant_id uuid NOT NULL, index text NOT NULL, doc_id text NOT NULL,
  op text NOT NULL CHECK (op IN ('upsert','delete')), generation bigint NOT NULL, payload jsonb, created_at timestamptz NOT NULL DEFAULT now(), processed_at timestamptz, attempts int NOT NULL DEFAULT 0);
CREATE INDEX ix_search_outbox_pending ON mp_search.search_outbox(processed_at) WHERE processed_at IS NULL;
CREATE SEQUENCE mp_search.generation_seq AS bigint;
CREATE TABLE mp_search.index_state (tenant_id uuid NOT NULL, index text NOT NULL, watermark bigint NOT NULL DEFAULT 0, rebuild_generation bigint NOT NULL DEFAULT 0,
  last_ok_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (tenant_id, index));
SELECT mp_platform.install_touch_triggers('mp_search');
