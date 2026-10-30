-- S4-C12 (P2-IM, 2026-10-27): tables that UakWeb only created at runtime (ensure_schema) become diesel migrations,
-- and the runtime/migration drifts of the updates store are fixed so the runtime code works on a migrated database.
-- The runtime CREATE ... IF NOT EXISTS statements stay as no-ops for databases built by these migrations.

-- ---------------------------------------------------------------- protocol storage (messaging/protocol_storage.rs)
-- Transport-level device keys and handshake randoms: keyed by device_id/random_key, no tenant payload (rlsExempt).
CREATE TABLE ab_im.device_ids (
  device_id                bigint NOT NULL,
  created_at               bigint NOT NULL,
  updated_at               bigint NOT NULL,
  PRIMARY KEY (device_id)
);
CREATE INDEX idx_device_ids_updated_at ON ab_im.device_ids USING btree (updated_at);
COMMENT ON TABLE ab_im.device_ids IS 'Supporting table of catalog:im_device R19 — UakWeb protocol device id registry (formerly runtime ensure_schema, S4-C12). Scylla: gap, see storage-parity.';

CREATE TABLE ab_im.device_records (
  device_id                bigint NOT NULL,
  symmetric_key            bytea NOT NULL,
  device_info              text,
  user_id                  bigint,
  created_at               bigint NOT NULL,
  expires_at               bigint NOT NULL,
  PRIMARY KEY (device_id)
);
CREATE INDEX idx_device_records_user_id ON ab_im.device_records USING btree (user_id);
CREATE INDEX idx_device_records_expires_at ON ab_im.device_records USING btree (expires_at);
COMMENT ON TABLE ab_im.device_records IS 'Supporting table of catalog:im_device R19 — UakWeb protocol device session key record (formerly runtime ensure_schema, S4-C12). Scylla: gap, see storage-parity.';

CREATE TABLE ab_im.randoms (
  random_key               text NOT NULL,
  random_value             bytea NOT NULL,
  device_id                bigint,
  created_at               bigint NOT NULL,
  expires_at               bigint NOT NULL,
  PRIMARY KEY (random_key)
);
CREATE INDEX idx_randoms_device_id ON ab_im.randoms USING btree (device_id);
CREATE INDEX idx_randoms_expires_at ON ab_im.randoms USING btree (expires_at);
COMMENT ON TABLE ab_im.randoms IS 'Supporting table of catalog:im_auth_session R19 — UakWeb protocol handshake randoms with expiry (formerly runtime ensure_schema, S4-C12). Scylla: gap, see storage-parity.';

-- ---------------------------------------------------------------- P2P call state (p2p/call.rs, feature p2p)
CREATE TABLE ab_im.p2p_call_states (
  app_id                   bigint NOT NULL,
  call_id                  character varying(128) NOT NULL,
  caller_account_id        bigint NOT NULL,
  caller_device_id         bigint NOT NULL,
  targets_proto            bytea NOT NULL,
  state                    character varying(32) NOT NULL,
  updated_at               bigint NOT NULL,
  tenant_id                uuid NOT NULL,
  PRIMARY KEY (app_id, call_id)
);
CREATE INDEX idx_p2p_call_states_caller ON ab_im.p2p_call_states USING btree (app_id, caller_account_id, updated_at);
COMMENT ON TABLE ab_im.p2p_call_states IS 'Supporting table of catalog:im_device R19 — UakWeb P2P call signalling state (feature p2p; formerly runtime ensure_schema, S4-C12). Scylla: gap, see storage-parity.';
CREATE TRIGGER tg_p2p_call_states_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.p2p_call_states
  FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.p2p_call_states ENABLE ALWAYS TRIGGER tg_p2p_call_states_tenant;

-- ---------------------------------------------------------------- D-S2-03 updates_dead_letters
-- Runtime (updates/event_bus/dead_letter_store.rs) tracks retry/claim state; app_id carries the tenant binding.
ALTER TABLE ab_im.updates_dead_letters
  ADD COLUMN app_id bigint,
  ADD COLUMN status text NOT NULL DEFAULT 'pending',
  ADD COLUMN attempt_count bigint NOT NULL DEFAULT 0,
  ADD COLUMN last_attempt_at bigint,
  ADD COLUMN next_retry_at bigint,
  ADD COLUMN resolved_at bigint,
  ADD COLUMN last_error text,
  ADD COLUMN claim_status text,
  ADD COLUMN watermark_may_have_advanced boolean NOT NULL DEFAULT false,
  ADD COLUMN delivery_seq_may_have_advanced boolean NOT NULL DEFAULT false,
  ADD COLUMN replayed_from_event_id text,
  ADD COLUMN tenant_id uuid,
  ADD CONSTRAINT ck_updates_dead_letters_status CHECK (status IN ('pending', 'retrying', 'resolved', 'terminal'));
-- Dead letters written before the fix carry no app binding and cannot be attributed to a tenant.
DELETE FROM ab_im.updates_dead_letters WHERE app_id IS NULL;
ALTER TABLE ab_im.updates_dead_letters
  ALTER COLUMN app_id SET NOT NULL,
  ALTER COLUMN tenant_id SET NOT NULL;
CREATE INDEX idx_updates_dead_letters_due ON ab_im.updates_dead_letters USING btree (status, next_retry_at, created_at);
CREATE TRIGGER tg_updates_dead_letters_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.updates_dead_letters
  FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.updates_dead_letters ENABLE ALWAYS TRIGGER tg_updates_dead_letters_tenant;

-- ---------------------------------------------------------------- D-S2-03b stream counters
-- The runtime counter store (updates/backends/diesel_unified_backend.rs) keeps deleted/confirmed watermarks on every
-- counter table; the UakWeb migration only had them on account/delivery seq counters.
ALTER TABLE ab_im.pts_counters ADD COLUMN deleted_value bigint NOT NULL DEFAULT 0, ADD COLUMN confirmed_value bigint NOT NULL DEFAULT 0;
ALTER TABLE ab_im.qts_counters ADD COLUMN deleted_value bigint NOT NULL DEFAULT 0, ADD COLUMN confirmed_value bigint NOT NULL DEFAULT 0;
ALTER TABLE ab_im.seq_counters ADD COLUMN deleted_value bigint NOT NULL DEFAULT 0, ADD COLUMN confirmed_value bigint NOT NULL DEFAULT 0;

-- ---------------------------------------------------------------- D-S2-03c cleanup_tasks
-- Runtime task store columns; updated_at/confirmed_qts/next_retry_at of the UakWeb migration are not maintained
-- by the runtime, so updated_at no longer blocks its inserts.
ALTER TABLE ab_im.cleanup_tasks
  ADD COLUMN shard_id integer NOT NULL DEFAULT 0,
  ADD COLUMN parameters text NOT NULL DEFAULT '',
  ADD COLUMN scheduled_at bigint,
  ADD COLUMN started_at bigint,
  ADD COLUMN completed_at bigint,
  ADD COLUMN error_message text,
  ALTER COLUMN updated_at DROP NOT NULL;
CREATE INDEX idx_cleanup_tasks_shard_status ON ab_im.cleanup_tasks USING btree (shard_id, status, created_at);
