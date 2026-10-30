-- S4 code follow-up (P2-IM, 2026-10-27): shared stateless helpers of the detailed-design baseline
-- (detailed-design/db/migrations/2026-10-26-000000_0000_platform), needed by the ab_im alignment migrations
-- that follow (guard_monotonic, guard_transition, forbid_update, uuid_v7, sha256/environment domains,
-- install_eventing). Copied verbatim from 0000_platform except the pgvector block: crates/backend has no
-- vector columns, and the extension stays where the test/ops environment installs it.
-- Idempotent (CREATE OR REPLACE / duplicate_object guards), so applying 0000_platform first is harmless.

-- 0000_platform.sql — shared, ownerless helpers (AB-DD-03).
-- ab_platform holds ONLY stateless functions and domains; it owns no business rows.
-- Every domain role gets USAGE/EXECUTE on it (roles.sql). Business tables never live here.
-- Target: PostgreSQL 17 (PG16 compatible for the local fallback).

CREATE SCHEMA IF NOT EXISTS ab_platform;
COMMENT ON SCHEMA ab_platform IS 'AB-DD-03 shared stateless helpers (uuid_v7, partition helpers, transition guards, vocab domains). No business data.';

-- ---------------------------------------------------------------- identifiers
-- UUIDv7 (RFC 9562): 48-bit unix ms + version 7 + random. PG17 has no native uuidv7() (PG18 adds it).
-- Services generate ids in Rust (uuid::Uuid::now_v7); this default is a fallback for ops/migrations.
CREATE OR REPLACE FUNCTION ab_platform.uuid_v7(p_ts timestamptz DEFAULT clock_timestamp())
RETURNS uuid LANGUAGE sql VOLATILE PARALLEL SAFE AS $$
  SELECT encode(
           set_bit(set_bit(
             overlay(uuid_send(gen_random_uuid())
                     PLACING substring(int8send(floor(extract(epoch FROM p_ts) * 1000)::bigint) FROM 3)
                     FROM 1 FOR 6),
           52, 1), 53, 1),
         'hex')::uuid
$$;
COMMENT ON FUNCTION ab_platform.uuid_v7(timestamptz) IS 'UUIDv7 generator (fallback; services generate ids in Rust).';

-- Lowest UUIDv7 for a timestamp: used as RANGE partition bound on uuid columns (time-ordered ids).
CREATE OR REPLACE FUNCTION ab_platform.uuid_v7_floor(p_ts timestamptz)
RETURNS uuid LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
  SELECT (lpad(to_hex(floor(extract(epoch FROM p_ts) * 1000)::bigint), 12, '0') || '7000' || '8000' || repeat('0', 12))::uuid
$$;
COMMENT ON FUNCTION ab_platform.uuid_v7_floor(timestamptz) IS 'Smallest UUIDv7 at the given instant; month partition bound helper.';

-- ---------------------------------------------------------------- vocabularies (DOMAIN = one place to expand)
DO $$ BEGIN
  CREATE DOMAIN ab_platform.environment AS text CHECK (VALUE IN ('sandbox', 'production'));
EXCEPTION WHEN duplicate_object THEN NULL; END $$;
COMMENT ON DOMAIN ab_platform.environment IS 'App environment; sandbox and production entitlements never mix (25 §1).';

DO $$ BEGIN
  CREATE DOMAIN ab_platform.meter_unit AS text
    CHECK (VALUE IN ('MTU', 'EMBED_TOKEN', 'RERANK_SEARCH_UNIT', 'IMAGE', 'VIDEO_SECOND', 'AUDIO_SECOND', 'TTS_CHAR'));
EXCEPTION WHEN duplicate_object THEN NULL; END $$;
COMMENT ON DOMAIN ab_platform.meter_unit IS 'catalog modelSupply.meterUnits (25 §11, 31章); no cross-unit conversion in v1.';

-- principal_kind: catalog principals.enabledPrincipalKinds. agent_employee is RESERVED (34 F1):
-- it is deliberately absent so every column of this domain rejects it with SQLSTATE 23514
-- (API layer maps to PRINCIPAL_KIND_NOT_ENABLED). Enable at AB-V12 via expand migration:
--   ALTER DOMAIN ab_platform.principal_kind DROP CONSTRAINT principal_kind_enabled;
--   ALTER DOMAIN ab_platform.principal_kind ADD CONSTRAINT principal_kind_enabled CHECK (VALUE IN (..., 'agent_employee'));
DO $$ BEGIN
  CREATE DOMAIN ab_platform.principal_kind AS text
    CONSTRAINT principal_kind_enabled CHECK (VALUE IN ('human_user', 'workload', 'developer_member', 'platform_operator'));
EXCEPTION WHEN duplicate_object THEN NULL; END $$;
COMMENT ON DOMAIN ab_platform.principal_kind IS '34 F1 principal kinds; agent_employee reserved and rejected until AB-V12.';

DO $$ BEGIN
  CREATE DOMAIN ab_platform.currency_code AS char(3) CHECK (VALUE ~ '^[A-Z]{3}$');
EXCEPTION WHEN duplicate_object THEN NULL; END $$;
COMMENT ON DOMAIN ab_platform.currency_code IS 'ISO-4217 code; money is bigint minor units + currency_code.';

DO $$ BEGIN
  CREATE DOMAIN ab_platform.sha256 AS bytea CHECK (octet_length(VALUE) = 32);
EXCEPTION WHEN duplicate_object THEN NULL; END $$;
COMMENT ON DOMAIN ab_platform.sha256 IS 'SHA-256 digest (content/request/payload/secret hashes).';

DO $$ BEGIN
  CREATE DOMAIN ab_platform.ref AS text CHECK (char_length(VALUE) BETWEEN 1 AND 256);
EXCEPTION WHEN duplicate_object THEN NULL; END $$;
COMMENT ON DOMAIN ab_platform.ref IS 'Caller-chosen natural key / external reference (slug, host id). Public typed ids (agt_..., 26 Crockford chars) are derived from uuid and never stored.';

-- ---------------------------------------------------------------- partition helpers
-- Create (if missing) the monthly RANGE partition of a uuid-v7-keyed parent covering p_month.
CREATE OR REPLACE FUNCTION ab_platform.ensure_uuid_month_partition(p_parent regclass, p_month date)
RETURNS text LANGUAGE plpgsql AS $$
DECLARE
  v_from date := date_trunc('month', p_month)::date;
  v_to   date := (date_trunc('month', p_month) + interval '1 month')::date;
  v_name text := (SELECT relname FROM pg_class WHERE oid = p_parent) || '_' || to_char(v_from, 'YYYYMM');
  v_nsp  text := (SELECT n.nspname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.oid = p_parent);
BEGIN
  IF to_regclass(format('%I.%I', v_nsp, v_name)) IS NULL THEN
    EXECUTE format('CREATE TABLE %I.%I PARTITION OF %s FOR VALUES FROM (%L) TO (%L)',
                   v_nsp, v_name, p_parent,
                   ab_platform.uuid_v7_floor(v_from::timestamp AT TIME ZONE 'UTC'),
                   ab_platform.uuid_v7_floor(v_to::timestamp AT TIME ZONE 'UTC'));
  END IF;
  RETURN v_nsp || '.' || v_name;
END $$;
COMMENT ON FUNCTION ab_platform.ensure_uuid_month_partition(regclass, date) IS 'Partition maintenance job: keep current+2 months ahead; DEFAULT partition must stay empty (alert).';

-- ---------------------------------------------------------------- trigger guards
-- State machine guard. TG_ARGV[0] = state column; TG_ARGV[1..] = allowed 'from>to' edges.
-- Unchanged state passes (CAS updates of other columns). Violation raises AB_INVALID_TRANSITION.
CREATE OR REPLACE FUNCTION ab_platform.guard_transition()
RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  v_col  text := TG_ARGV[0];
  v_from text := to_jsonb(OLD) ->> v_col;
  v_to   text := to_jsonb(NEW) ->> v_col;
  i int;
BEGIN
  IF v_from IS NOT DISTINCT FROM v_to THEN RETURN NEW; END IF;
  FOR i IN 1 .. TG_NARGS - 1 LOOP
    IF TG_ARGV[i] = v_from || '>' || v_to THEN RETURN NEW; END IF;
  END LOOP;
  RAISE EXCEPTION 'AB_INVALID_TRANSITION %.%: % -> %', TG_TABLE_SCHEMA, TG_TABLE_NAME, v_from, v_to
    USING ERRCODE = 'P0001';
END $$;

-- Monotonic counters/revisions. TG_ARGV = column names that may never decrease.
CREATE OR REPLACE FUNCTION ab_platform.guard_monotonic()
RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE c text; v_lt boolean;
BEGIN
  FOREACH c IN ARRAY TG_ARGV LOOP
    -- typed comparison (bigint, integer, timestamptz ...) via the row type itself
    EXECUTE format('SELECT ($1).%I < ($2).%I', c, c) INTO v_lt USING NEW, OLD;
    IF v_lt THEN
      RAISE EXCEPTION 'AB_NON_MONOTONIC %.%.%: % -> %', TG_TABLE_SCHEMA, TG_TABLE_NAME, c, to_jsonb(OLD) ->> c, to_jsonb(NEW) ->> c
        USING ERRCODE = 'P0001';
    END IF;
  END LOOP;
  RETURN NEW;
END $$;

-- Append-only rows (defence in depth on top of REVOKE UPDATE/DELETE).
CREATE OR REPLACE FUNCTION ab_platform.forbid_update()
RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  RAISE EXCEPTION 'AB_APPEND_ONLY %.%', TG_TABLE_SCHEMA, TG_TABLE_NAME USING ERRCODE = 'P0001';
END $$;

-- ---------------------------------------------------------------- eventing (ADR-0006 revised, F2-B algorithms/01)
-- Cursor monotonic guard with an explicit, audited repair escape hatch (eventing.ReplayEvents consumer repair):
-- SET LOCAL ab.cursor_repair = 'on' inside the repair transaction only.
CREATE OR REPLACE FUNCTION ab_platform.guard_cursor_monotonic()
RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.last_seq < OLD.last_seq AND coalesce(current_setting('ab.cursor_repair', true), '') <> 'on' THEN
    RAISE EXCEPTION 'AB_NON_MONOTONIC %.%.last_seq: % -> %', TG_TABLE_SCHEMA, TG_TABLE_NAME, OLD.last_seq, NEW.last_seq USING ERRCODE = 'P0001';
  END IF;
  RETURN NEW;
END $$;
COMMENT ON FUNCTION ab_platform.guard_cursor_monotonic() IS 'inbox_key_cursor.last_seq never decreases except inside a documented consumer repair txn (ab.cursor_repair=on).';

-- Installs the five per-domain eventing tables in schema p_schema for owner domain p_domain (one call per owner
-- migration). Producer side: domain_outbox (written with the business change) + outbox_delivery (one row per
-- subscribed consumer, created by the relay fan-out) + relay_lease (partition fencing). Consumer side: domain_inbox
-- (dedup + handler result) + inbox_key_cursor (per-(producer, ordering_key) order gate). No cross-schema grants:
-- delivery is the internal eventing.Deliver call, never a cross-schema read.
CREATE OR REPLACE FUNCTION ab_platform.install_eventing(p_schema text, p_domain text)
RETURNS void LANGUAGE plpgsql AS $fn$
BEGIN
  EXECUTE format($q$
    CREATE TABLE %1$I.domain_outbox (
      domain          text NOT NULL DEFAULT %2$L CONSTRAINT ck_domain_outbox_domain CHECK (domain = %2$L),
      event_id        uuid NOT NULL DEFAULT ab_platform.uuid_v7(),
      domain_seq      bigint GENERATED ALWAYS AS IDENTITY,
      event_type      text NOT NULL,
      schema_version  integer NOT NULL DEFAULT 1,
      aggregate_ref   text NOT NULL,
      ordering_key    text NOT NULL,
      causation_ref   text,
      traceparent     text,
      tenant_id       uuid,
      occurred_at     timestamptz NOT NULL DEFAULT now(),
      payload         jsonb NOT NULL,
      state           text NOT NULL DEFAULT 'pending' CONSTRAINT ck_domain_outbox_state CHECK (state IN ('pending', 'fanned_out', 'archived')),
      fanned_out_at   timestamptz,
      archived_at     timestamptz,
      PRIMARY KEY (domain, event_id)
    );
    COMMENT ON TABLE %1$I.domain_outbox IS %3$L;
    CREATE UNIQUE INDEX uq_domain_outbox__seq ON %1$I.domain_outbox (domain_seq);
    CREATE INDEX ix_domain_outbox__state_seq ON %1$I.domain_outbox (state, domain_seq) WHERE state <> 'archived';
    CREATE TRIGGER tg_domain_outbox_transition BEFORE UPDATE OF state ON %1$I.domain_outbox FOR EACH ROW
      EXECUTE FUNCTION ab_platform.guard_transition('state', 'pending>fanned_out', 'fanned_out>archived');

    CREATE TABLE %1$I.outbox_delivery (
      event_id         uuid NOT NULL,
      consumer         text NOT NULL CONSTRAINT ck_outbox_delivery_consumer CHECK (consumer IN
                         ('core', 'connector', 'im', 'media', 'runtime', 'model', 'billing', 'memory', 'collab', 'governance', 'search', 'analytics')),
      ordering_key     text NOT NULL,
      domain_seq       bigint NOT NULL,
      prev_seq_for_key bigint,
      state            text NOT NULL DEFAULT 'pending' CONSTRAINT ck_outbox_delivery_state CHECK (state IN ('pending', 'inflight', 'delivered', 'dead')),
      attempts         integer NOT NULL DEFAULT 0 CONSTRAINT ck_outbox_delivery_attempts CHECK (attempts >= 0),
      next_attempt_at  timestamptz NOT NULL DEFAULT now(),
      last_error       text,
      skip             boolean NOT NULL DEFAULT false,
      replay_ref       uuid,
      lease_epoch      bigint NOT NULL DEFAULT 0,
      created_at       timestamptz NOT NULL DEFAULT now(),
      updated_at       timestamptz NOT NULL DEFAULT now(),
      PRIMARY KEY (event_id, consumer)
    );
    COMMENT ON TABLE %1$I.outbox_delivery IS %4$L;
    CREATE INDEX ix_outbox_delivery__lane ON %1$I.outbox_delivery (consumer, ordering_key, domain_seq);
    CREATE INDEX ix_outbox_delivery__due ON %1$I.outbox_delivery (next_attempt_at) WHERE state = 'pending';
    CREATE TRIGGER tg_outbox_delivery_transition BEFORE UPDATE OF state ON %1$I.outbox_delivery FOR EACH ROW
      EXECUTE FUNCTION ab_platform.guard_transition('state', 'pending>inflight', 'inflight>delivered', 'inflight>pending', 'inflight>dead', 'dead>pending');

    CREATE TABLE %1$I.relay_lease (
      partition_no integer PRIMARY KEY CONSTRAINT ck_relay_lease_partition CHECK (partition_no >= 0),
      holder       text,
      epoch        bigint NOT NULL DEFAULT 0,
      expires_at   timestamptz,
      updated_at   timestamptz NOT NULL DEFAULT now()
    );
    COMMENT ON TABLE %1$I.relay_lease IS %5$L;
    CREATE TRIGGER tg_relay_lease_monotonic BEFORE UPDATE ON %1$I.relay_lease FOR EACH ROW
      EXECUTE FUNCTION ab_platform.guard_monotonic('epoch');

    CREATE TABLE %1$I.domain_inbox (
      consumer            text NOT NULL DEFAULT %2$L CONSTRAINT ck_domain_inbox_consumer CHECK (consumer = %2$L),
      producer            text NOT NULL CONSTRAINT ck_domain_inbox_producer CHECK (producer IN
                            ('core', 'connector', 'im', 'media', 'runtime', 'model', 'billing', 'memory', 'collab', 'governance')),
      event_id            uuid NOT NULL,
      event_type          text NOT NULL,
      domain_seq          bigint NOT NULL,
      ordering_key        text NOT NULL,
      handler_result_hash bytea,
      reject_reason       text,
      state               text NOT NULL CONSTRAINT ck_domain_inbox_state CHECK (state IN ('applied', 'skipped', 'rejected')),
      received_at         timestamptz NOT NULL DEFAULT now(),
      applied_at          timestamptz,
      PRIMARY KEY (consumer, producer, event_id)
    );
    COMMENT ON TABLE %1$I.domain_inbox IS %6$L;
    CREATE TRIGGER tg_domain_inbox_immutable BEFORE UPDATE ON %1$I.domain_inbox FOR EACH ROW EXECUTE FUNCTION ab_platform.forbid_update();

    CREATE TABLE %1$I.inbox_key_cursor (
      producer     text NOT NULL,
      ordering_key text NOT NULL,
      last_seq     bigint NOT NULL DEFAULT 0,
      updated_at   timestamptz NOT NULL DEFAULT now(),
      PRIMARY KEY (producer, ordering_key)
    );
    COMMENT ON TABLE %1$I.inbox_key_cursor IS %7$L;
    CREATE TRIGGER tg_inbox_key_cursor_monotonic BEFORE UPDATE ON %1$I.inbox_key_cursor FOR EACH ROW
      EXECUTE FUNCTION ab_platform.guard_cursor_monotonic();
  $q$, p_schema, p_domain,
    format('catalog:domain_outbox R10 R18 — %s producer outbox written with the business change; per-consumer delivery in outbox_delivery (ADR-0006 revised: producer push via eventing.Deliver).', p_domain),
    format('catalog:outbox_delivery R10 R18 — %s relay fan-out: one row per (event, subscribed consumer); lane (consumer, ordering_key, domain_seq); updates fenced by relay_lease epoch; dead→pending only via eventing.RetryDeliveries.', p_domain),
    format('catalog:relay_lease R10 R18 — %s relay partition lease (hash(ordering_key) %% partitions); epoch strictly increases on every acquisition (fencing token).', p_domain),
    format('catalog:domain_inbox R10 R18 — %s consumer dedup by (producer, event_id); inbox row, handler side effects and inbox_key_cursor commit in one local txn (immutable).', p_domain),
    format('catalog:inbox_key_cursor R10 R18 — %s consumer order gate: last applied domain_seq per (producer, ordering_key); monotonic except audited repair.', p_domain));
END $fn$;
COMMENT ON FUNCTION ab_platform.install_eventing(text, text) IS 'Creates the per-domain eventing tables (ADR-0006 revised; catalog PerDomain resources domain_outbox, outbox_delivery, relay_lease, domain_inbox, inbox_key_cursor).';
