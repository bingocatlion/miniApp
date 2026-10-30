-- f2 task 2.6 (ADR-0001): P2P table statements removed from the upstream test chain; the tenant-scoped P2P tables come with the ab_im_p2p migration (f5 task 7.1).
-- S4-C01 (P2-IM, 2026-10-27): the 47 UakWeb IM tables move into schema ab_im (detailed-design/db/im-alignment.md
-- §6, 0003_im). Indexes, constraints, owned sequences (bigserial) and triggers move with each table.
--
-- Name resolution: UakWeb code and its runtime ensure_schema DDL use unqualified table names (diesel schema.rs,
-- sql_query strings). The database default search_path becomes `ab_im, public`, so every new session resolves
-- IM tables in ab_im and the remaining tables (files, documents, tenants, ...) in public. The session that runs
-- this migration switches too, so later migrations in the same session resolve the same way. A database that
-- never ran this migration (runtime-only test databases) keeps working: a missing schema in search_path is
-- skipped. The service roles carry the same default (ALTER ROLE ab_im_app/ab_im_worker, 2026-10-27-100013).
CREATE SCHEMA IF NOT EXISTS ab_im;
COMMENT ON SCHEMA ab_im IS 'AB-DD-03 IM domain (ADR-0001). UakWeb IM tables are authoritative (baseline.10). Single writer: ab_im_app.';

ALTER TABLE public.account_seq_counters SET SCHEMA ab_im;
ALTER TABLE public.admin_user_devices SET SCHEMA ab_im;
ALTER TABLE public.auth_refresh_sessions SET SCHEMA ab_im;
ALTER TABLE public.auth_session_outbox SET SCHEMA ab_im;
ALTER TABLE public.authorization_policies SET SCHEMA ab_im;
ALTER TABLE public.authorization_policy_audit SET SCHEMA ab_im;
ALTER TABLE public.authorization_policy_event_outbox SET SCHEMA ab_im;
ALTER TABLE public.authorization_policy_expiry SET SCHEMA ab_im;
ALTER TABLE public.channel_join_requests SET SCHEMA ab_im;
ALTER TABLE public.channel_participants SET SCHEMA ab_im;
ALTER TABLE public.channel_pts_messages SET SCHEMA ab_im;
ALTER TABLE public.channels SET SCHEMA ab_im;
ALTER TABLE public.chat_participants SET SCHEMA ab_im;
ALTER TABLE public.chats SET SCHEMA ab_im;
ALTER TABLE public.cleanup_tasks SET SCHEMA ab_im;
ALTER TABLE public.delivery_msg_id_map SET SCHEMA ab_im;
ALTER TABLE public.delivery_seq_counters SET SCHEMA ab_im;
ALTER TABLE public.device_profile_records SET SCHEMA ab_im;
ALTER TABLE public.device_push_tokens SET SCHEMA ab_im;
ALTER TABLE public.device_token_endpoint_locks SET SCHEMA ab_im;
ALTER TABLE public.device_token_endpoint_outbox SET SCHEMA ab_im;
ALTER TABLE public.device_token_endpoint_owners SET SCHEMA ab_im;
ALTER TABLE public.device_token_endpoints SET SCHEMA ab_im;
ALTER TABLE public.device_token_key_retirement_audit SET SCHEMA ab_im;
ALTER TABLE public.device_token_key_retirement_freeze SET SCHEMA ab_im;
ALTER TABLE public.dialogs SET SCHEMA ab_im;
ALTER TABLE public.event_dedup SET SCHEMA ab_im;
ALTER TABLE public.external_push_failures SET SCHEMA ab_im;
ALTER TABLE public.forum_topics SET SCHEMA ab_im;
ALTER TABLE public.protocol_id_allocators SET SCHEMA ab_im;
ALTER TABLE public.protocol_messages SET SCHEMA ab_im;
ALTER TABLE public.protocol_offline_messages SET SCHEMA ab_im;
ALTER TABLE public.pts_counters SET SCHEMA ab_im;
ALTER TABLE public.pts_messages SET SCHEMA ab_im;
ALTER TABLE public.push_progress SET SCHEMA ab_im;
ALTER TABLE public.qts_counters SET SCHEMA ab_im;
ALTER TABLE public.qts_messages SET SCHEMA ab_im;
ALTER TABLE public.seq_counters SET SCHEMA ab_im;
ALTER TABLE public.seq_queue SET SCHEMA ab_im;
ALTER TABLE public.tenant_app_id_mappings SET SCHEMA ab_im;
ALTER TABLE public.updates_dead_letters SET SCHEMA ab_im;
ALTER TABLE public.user_blocked_users SET SCHEMA ab_im;
ALTER TABLE public.user_contacts SET SCHEMA ab_im;
ALTER TABLE public.user_privacy_rules SET SCHEMA ab_im;
ALTER TABLE public.users SET SCHEMA ab_im;

-- The session-write trigger function of 2026-08-09-000027 reads authorization_policies/auth_refresh_sessions
-- unqualified; it moves with its tables and pins its own search_path (independent of the caller's).
ALTER FUNCTION public.refresh_authorization_policy_expiry() SET SCHEMA ab_im;
ALTER FUNCTION ab_im.refresh_authorization_policy_expiry() SET search_path = ab_im, public;

-- Set-once guard for UakWeb columns that Agent Base fixes after the first write (chats cutover pointers).
CREATE OR REPLACE FUNCTION ab_im.guard_set_once()
RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  c text; o text; n text;
BEGIN
  FOREACH c IN ARRAY TG_ARGV LOOP
    o := to_jsonb(OLD) ->> c;
    n := to_jsonb(NEW) ->> c;
    IF o IS NOT NULL AND n IS DISTINCT FROM o THEN
      RAISE EXCEPTION 'AB_IMMUTABLE ab_im.%.%: % -> %', TG_TABLE_NAME, c, o, n USING ERRCODE = 'P0001';
    END IF;
  END LOOP;
  RETURN NEW;
END $$;
COMMENT ON FUNCTION ab_im.guard_set_once() IS 'Columns named in TG_ARGV may be set once (NULL -> value) and never changed afterwards (chats cutover pointers).';

-- Default search_path for new sessions of this database (requires database owner or superuser; the migrator
-- role owns the database in every environment). Skipped with a NOTICE otherwise: the ab_im_app/ab_im_worker role
-- default (2026-10-27-100013) covers the service connections in that case.
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_database d WHERE d.datname = current_database()
               AND (pg_has_role(current_user, d.datdba, 'USAGE')
                    OR (SELECT rolsuper FROM pg_roles WHERE rolname = current_user))) THEN
    EXECUTE format('ALTER DATABASE %I SET search_path = ab_im, public', current_database());
  ELSE
    RAISE NOTICE 'ab_im: not database owner, database search_path unchanged';
  END IF;
END $$;
SET search_path = ab_im, public;
