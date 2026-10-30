-- 0000_mp_platform (db/schema.md §0, §2, §11 async_job; ADR-0002 partitions): shared helpers and platform tables.
-- Runs as mp_migrator (owner). Every later migration depends on uuid_v7(), the sha256/environment DOMAINs and
-- touch_updated_at().
CREATE SCHEMA mp_platform;
COMMENT ON SCHEMA mp_platform IS 'Shared helpers (uuid_v7, DOMAINs, triggers, partition helpers) and platform tables.';

-- UUIDv7 (RFC 9562): 48-bit unix ms + version 7 + random. PG17 has no native uuidv7(). Services generate ids in
-- Rust; this default is the database fallback. [搬: 0000_platform uuid_v7]
CREATE FUNCTION mp_platform.uuid_v7(p_ts timestamptz DEFAULT clock_timestamp())
RETURNS uuid LANGUAGE sql VOLATILE PARALLEL SAFE AS $$
  SELECT encode(
           set_bit(set_bit(
             overlay(uuid_send(gen_random_uuid())
                     PLACING substring(int8send(floor(extract(epoch FROM p_ts) * 1000)::bigint) FROM 3)
                     FROM 1 FOR 6),
           52, 1), 53, 1),
         'hex')::uuid
$$;

CREATE DOMAIN mp_platform.sha256 AS bytea CHECK (octet_length(VALUE) = 32);
COMMENT ON DOMAIN mp_platform.sha256 IS 'SHA-256 digest (32 bytes): token, code, request and content hashes.';
CREATE DOMAIN mp_platform.environment AS text CHECK (VALUE IN ('sandbox', 'production'));

-- updated_at maintenance (ids-time-config.md §2).
CREATE FUNCTION mp_platform.touch_updated_at()
RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  NEW.updated_at := now();
  RETURN NEW;
END $$;

-- Installs trg_touch_updated_at on every table of p_schema that has an updated_at column (idempotent).
CREATE FUNCTION mp_platform.install_touch_triggers(p_schema text)
RETURNS void LANGUAGE plpgsql AS $$
DECLARE t record;
BEGIN
  FOR t IN
    SELECT c.oid::regclass AS rel
      FROM pg_class c
      JOIN pg_namespace n ON n.oid = c.relnamespace
      JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = 'updated_at' AND NOT a.attisdropped
     WHERE n.nspname = p_schema AND c.relkind IN ('r', 'p') AND NOT c.relispartition
       AND NOT EXISTS (SELECT 1 FROM pg_trigger g WHERE g.tgrelid = c.oid AND g.tgname = 'trg_touch_updated_at')
  LOOP
    EXECUTE format('CREATE TRIGGER trg_touch_updated_at BEFORE UPDATE ON %s FOR EACH ROW EXECUTE FUNCTION mp_platform.touch_updated_at()', t.rel);
  END LOOP;
END $$;

-- RANGE (created_at) partition helpers (db/schema.md §13). Bounds are UTC days / months. Used by the migrations for
-- the first partitions and by the partition_maintainer worker afterwards. Return the partition name.
CREATE FUNCTION mp_platform.ensure_day_partition(p_parent regclass, p_day date)
RETURNS text LANGUAGE plpgsql AS $$
DECLARE
  v_schema text; v_table text; v_name text;
BEGIN
  SELECT n.nspname, c.relname INTO v_schema, v_table
    FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.oid = p_parent;
  v_name := v_table || '_p' || to_char(p_day, 'YYYYMMDD');
  IF to_regclass(format('%I.%I', v_schema, v_name)) IS NULL THEN
    EXECUTE format('CREATE TABLE %I.%I PARTITION OF %s FOR VALUES FROM (%L) TO (%L)', v_schema, v_name, p_parent,
                   (p_day::timestamp AT TIME ZONE 'UTC'), ((p_day + 1)::timestamp AT TIME ZONE 'UTC'));
  END IF;
  RETURN v_name;
END $$;

CREATE FUNCTION mp_platform.ensure_month_partition(p_parent regclass, p_month date)
RETURNS text LANGUAGE plpgsql AS $$
DECLARE
  v_schema text; v_table text; v_name text; v_from date := date_trunc('month', p_month)::date;
BEGIN
  SELECT n.nspname, c.relname INTO v_schema, v_table
    FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.oid = p_parent;
  v_name := v_table || '_p' || to_char(v_from, 'YYYYMM');
  IF to_regclass(format('%I.%I', v_schema, v_name)) IS NULL THEN
    EXECUTE format('CREATE TABLE %I.%I PARTITION OF %s FOR VALUES FROM (%L) TO (%L)', v_schema, v_name, p_parent,
                   (v_from::timestamp AT TIME ZONE 'UTC'), ((v_from + interval '1 month')::timestamp AT TIME ZONE 'UTC'));
  END IF;
  RETURN v_name;
END $$;

-- First partitions: p_days daily partitions from today (UTC) / p_months monthly partitions from the current month.
CREATE FUNCTION mp_platform.ensure_day_partitions(p_parent regclass, p_days int)
RETURNS void LANGUAGE sql AS $$
  SELECT mp_platform.ensure_day_partition(p_parent, (now() AT TIME ZONE 'UTC')::date + i) FROM generate_series(0, p_days - 1) AS i
$$;
CREATE FUNCTION mp_platform.ensure_month_partitions(p_parent regclass, p_months int)
RETURNS void LANGUAGE sql AS $$
  SELECT mp_platform.ensure_month_partition(p_parent, ((date_trunc('month', now() AT TIME ZONE 'UTC') + make_interval(months => i))::date))
    FROM generate_series(0, p_months - 1) AS i
$$;

-- §2
CREATE TABLE mp_platform.idempotency_key (
  tenant_id uuid NOT NULL, surface text NOT NULL, principal text NOT NULL, request_id uuid NOT NULL,
  request_hash mp_platform.sha256 NOT NULL, status_code int NOT NULL, response jsonb NOT NULL,
  expires_at timestamptz NOT NULL, created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (tenant_id, surface, principal, request_id));
CREATE INDEX ix_idem_expires ON mp_platform.idempotency_key(expires_at);
CREATE TABLE mp_platform.platform_settings (key text PRIMARY KEY, value jsonb NOT NULL, revision bigint NOT NULL DEFAULT 1, updated_by uuid,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE mp_platform.worker_lease (name text PRIMARY KEY, holder text NOT NULL, expires_at timestamptz NOT NULL, fencing bigint NOT NULL DEFAULT 0,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());

-- §11 (async tasks: export, rebuild, backfill)
CREATE TABLE mp_platform.async_job (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, kind text NOT NULL, params jsonb NOT NULL,
  state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','running','done','failed')), attempts int NOT NULL DEFAULT 0, result_ref text,
  created_by bigint, created_at timestamptz NOT NULL DEFAULT now(), finished_at timestamptz);

SELECT mp_platform.install_touch_triggers('mp_platform');
