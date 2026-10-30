-- 0100_ab_im_baseline (feature `im`; ADR-0007, db/schema.md §0 0100+, ADR-0001, ADR-0002).
-- One baseline instead of the upstream 2026-10-27-1000xx_ab_im_* / 2026-10-29-100014 chain, which presupposes the
-- ~23 earlier upstream IM migrations and moves core tables into ab_im. Generated from `pg_dump --schema-only -n ab_im`
-- of the full upstream chain (crates/mp-server/migrations at f2, commit 37e89b7) after these edits (ADR-0007 §2):
--   * core tables are not part of the set and never move: users, auth_refresh_sessions, auth_session_outbox stay in
--     public (0001); ab_im.documents.creator_id references public.users(id), documents.file_id public.files(id);
--   * the session-write trigger authorization_policy_expiry_after_session_write is not installed on the core table
--     public.auth_refresh_sessions (its function stays in ab_im);
--   * p2p_peers / p2p_mailbox_items are not created here (ADR-0001: rebuilt by `ab_im_p2p`, f5 task 7.1);
--   * IM tables the upstream chain left in public move to ab_im: documents (+ type document_type), admin_logs
--     (ADR-0002), moderation_keywords, moderation_reports, moderation_report_outbox; social / billing tables marked
--     delete in backend-copy-plan.md §2 (feed_*, admin_feed_*, admin_bot_accounts, matchmaking*, billing_quotas) and
--     upstream audit_logs (ADR-0002) are not created;
--   * ab_platform.{uuid_v7, sha256, environment} -> mp_platform (0000); the stateless trigger guards guard_transition,
--     guard_monotonic, forbid_update, guard_cursor_monotonic live in ab_im.
-- RLS: every ab_im table with `tenant_id uuid NOT NULL` gets p_tenant_isolation here (upstream ab_im_rls template,
-- GUC ab.tenant_id, fail closed); db/rls.sql adds p_worker_all (ab_im_worker) and p_ops_read (mp_ops_readonly) and
-- db/roles.sql the ab_im_* roles, grants and their search_path default (ab_im, public). The database-level
-- search_path is not changed (upstream did): diesel would then create / read __diesel_schema_migrations in ab_im.
-- The ab_im tables without tenant_id are class C in rls-exempt.json.
-- Runs as mp_migrator inside one transaction.
SET LOCAL check_function_bodies = false;
SET LOCAL client_min_messages = warning;

CREATE SCHEMA ab_im;

COMMENT ON SCHEMA ab_im IS 'AB-DD-03 IM domain (ADR-0001). upstream IM tables, baseline ADR-0007. Single writer: ab_im_app.';

CREATE TYPE ab_im.document_type AS ENUM (
    'image',
    'video',
    'audio',
    'gif',
    'pdf',
    'word',
    'excel',
    'powerpoint',
    'text',
    'archive',
    'other'
);

CREATE FUNCTION ab_im.app_tenant_id(p_app_id bigint) RETURNS uuid
    LANGUAGE sql STABLE SECURITY DEFINER
    SET search_path TO 'ab_im', 'pg_temp'
    AS $$
  SELECT tenant_id FROM ab_im.tenant_app_id_mappings WHERE app_id = p_app_id
$$;

COMMENT ON FUNCTION ab_im.app_tenant_id(p_app_id bigint) IS 'Tenant bound to a protocol app_id (D2); used by TenantTx and ab_im.derive_tenant_id().';

CREATE FUNCTION ab_im.bump_stream_epoch_on_reset() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
  IF NEW.counter_value < OLD.counter_value AND NEW.stream_epoch <= OLD.stream_epoch THEN
    NEW.stream_epoch := OLD.stream_epoch + 1;
  END IF;
  RETURN NEW;
END $$;

COMMENT ON FUNCTION ab_im.bump_stream_epoch_on_reset() IS 'A pts counter that moves backwards (reset) starts a new stream epoch (S4-C13, D8).';

CREATE FUNCTION ab_im.derive_tenant_id() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path TO 'ab_im', 'pg_temp'
    AS $$
DECLARE
  v_app_id bigint := (to_jsonb(NEW) ->> 'app_id')::bigint;
  v_bound  uuid   := ab_im.app_tenant_id(v_app_id);
  v_txn    uuid   := nullif(current_setting('ab.tenant_id', true), '')::uuid;
BEGIN
  NEW.tenant_id := coalesce(NEW.tenant_id, v_bound, v_txn);
  IF NEW.tenant_id IS NULL THEN
    RAISE EXCEPTION 'AB_TENANT_UNRESOLVED ab_im.%: app_id % has no tenant_app_id_mappings row', TG_TABLE_NAME, v_app_id
      USING ERRCODE = '23502';
  END IF;
  IF v_bound IS NOT NULL AND NEW.tenant_id <> v_bound THEN
    RAISE EXCEPTION 'AB_TENANT_MISMATCH ab_im.%: tenant % is not bound to app_id %', TG_TABLE_NAME, NEW.tenant_id, v_app_id
      USING ERRCODE = '23514';
  END IF;
  IF v_txn IS NOT NULL AND NEW.tenant_id <> v_txn THEN
    RAISE EXCEPTION 'AB_TENANT_MISMATCH ab_im.%: row tenant % differs from the transaction tenant', TG_TABLE_NAME, NEW.tenant_id
      USING ERRCODE = '42501';
  END IF;
  RETURN NEW;
END $$;

COMMENT ON FUNCTION ab_im.derive_tenant_id() IS 'BEFORE INSERT/UPDATE: tenant_id = explicit value, else the app_id binding, else the TenantTx tenant; contradictions are rejected (S4-C02).';

CREATE FUNCTION ab_im.forbid_update() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
  RAISE EXCEPTION 'AB_APPEND_ONLY %.%', TG_TABLE_SCHEMA, TG_TABLE_NAME USING ERRCODE = 'P0001';
END $$;

CREATE FUNCTION ab_im.guard_cursor_monotonic() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
  IF NEW.last_seq < OLD.last_seq AND coalesce(current_setting('ab.cursor_repair', true), '') <> 'on' THEN
    RAISE EXCEPTION 'AB_NON_MONOTONIC %.%.last_seq: % -> %', TG_TABLE_SCHEMA, TG_TABLE_NAME, OLD.last_seq, NEW.last_seq USING ERRCODE = 'P0001';
  END IF;
  RETURN NEW;
END $$;

COMMENT ON FUNCTION ab_im.guard_cursor_monotonic() IS 'inbox_key_cursor.last_seq never decreases except inside a documented consumer repair txn (ab.cursor_repair=on).';

CREATE FUNCTION ab_im.guard_monotonic() RETURNS trigger
    LANGUAGE plpgsql
    AS $_$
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
END $_$;

CREATE FUNCTION ab_im.guard_set_once() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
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

CREATE FUNCTION ab_im.guard_transition() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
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

CREATE FUNCTION ab_im.legacy_ab_app_id(p_tenant_id uuid, p_app_id bigint) RETURNS uuid
    LANGUAGE sql IMMUTABLE PARALLEL SAFE
    AS $$
  SELECT encode(substring(sha256(convert_to('ab-im-legacy-app:' || p_tenant_id::text || ':' || p_app_id::text, 'UTF8')) FROM 1 FOR 16), 'hex')::uuid
$$;

COMMENT ON FUNCTION ab_im.legacy_ab_app_id(p_tenant_id uuid, p_app_id bigint) IS 'Interim ab_app_id for app_ids registered without a Core app provisioning event (S4-C03); replaced when Core binds the app.';

CREATE FUNCTION ab_im.refresh_authorization_policy_expiry() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path TO 'ab_im', 'public'
    AS $$
BEGIN
    DELETE FROM authorization_policy_expiry
    WHERE tenant_id = NEW.tenant_id AND app_id = NEW.app_id AND user_id = NEW.user_id;

    INSERT INTO authorization_policy_expiry (tenant_id, app_id, user_id, policy_version, due_at_ms)
    SELECT p.tenant_id, p.app_id, p.user_id, p.version,
           FLOOR(EXTRACT(EPOCH FROM MIN(s.last_seen_at + p.authorization_ttl_days * INTERVAL '1 day')) * 1000)::bigint
    FROM authorization_policies p
    JOIN auth_refresh_sessions s
      ON s.tenant_id = p.tenant_id AND s.app_id = p.app_id AND s.user_id = p.user_id
    WHERE p.tenant_id = NEW.tenant_id AND p.app_id = NEW.app_id AND p.user_id = NEW.user_id
      AND s.revoked_at IS NULL AND s.expires_at > NOW()
    GROUP BY p.tenant_id, p.app_id, p.user_id;
    RETURN NEW;
END;
$$;

CREATE FUNCTION ab_im.update_documents_updated_at() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
    NEW.updated_at = NOW();
    RETURN NEW;
END;
$$;

CREATE TABLE ab_im.account_seq_counters (
    partition_key text NOT NULL,
    shard_id integer DEFAULT 0 NOT NULL,
    counter_value bigint DEFAULT 0 NOT NULL,
    deleted_value bigint DEFAULT 0 NOT NULL,
    confirmed_value bigint DEFAULT 0 NOT NULL,
    last_update_time bigint DEFAULT 0 NOT NULL
);

CREATE TABLE ab_im.admin_logs (
    id bigint NOT NULL,
    app_id bigint DEFAULT 0 NOT NULL,
    peer_id bigint NOT NULL,
    peer_type character varying(20) NOT NULL,
    admin_id bigint NOT NULL,
    action character varying(100) NOT NULL,
    action_data jsonb,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE SEQUENCE ab_im.admin_logs_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

ALTER SEQUENCE ab_im.admin_logs_id_seq OWNED BY ab_im.admin_logs.id;

CREATE TABLE ab_im.admin_user_devices (
    app_id bigint NOT NULL,
    user_id bigint NOT NULL,
    tenant_id uuid NOT NULL,
    device_id bigint NOT NULL,
    platform character varying(64) NOT NULL,
    status character varying(32) DEFAULT 'active'::character varying NOT NULL,
    first_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    last_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    last_ip character varying(128),
    user_agent text,
    capabilities text DEFAULT '{}'::text NOT NULL,
    revoked_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT ck_admin_user_devices_status CHECK (((status)::text = ANY (ARRAY['registered'::text, 'active'::text, 'revoked'::text])))
);

CREATE TABLE ab_im.authorization_policies (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    user_id bigint NOT NULL,
    authorization_ttl_days integer NOT NULL,
    version bigint NOT NULL,
    updated_at timestamp without time zone DEFAULT CURRENT_TIMESTAMP NOT NULL,
    updated_by_session_id uuid NOT NULL,
    CONSTRAINT authorization_policies_authorization_ttl_days_check CHECK ((authorization_ttl_days > 0)),
    CONSTRAINT authorization_policies_version_check CHECK ((version > 0))
);

CREATE TABLE ab_im.authorization_policy_audit (
    event_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    user_id bigint NOT NULL,
    old_ttl_days integer,
    new_ttl_days integer NOT NULL,
    policy_version bigint NOT NULL,
    actor_session_id uuid NOT NULL,
    occurred_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE TABLE ab_im.authorization_policy_event_outbox (
    event_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    user_id bigint NOT NULL,
    policy_version bigint NOT NULL,
    status text NOT NULL,
    retry_count integer DEFAULT 0 NOT NULL,
    next_attempt_at_ms bigint NOT NULL,
    lease_owner text,
    lease_token uuid,
    lease_expires_at_ms bigint,
    last_error text,
    delivered_at_ms bigint,
    CONSTRAINT authorization_policy_event_outbox_policy_version_check CHECK ((policy_version > 0)),
    CONSTRAINT authorization_policy_event_outbox_retry_count_check CHECK ((retry_count >= 0)),
    CONSTRAINT authorization_policy_event_outbox_status_check CHECK ((status = ANY (ARRAY['pending'::text, 'leased'::text, 'delivered'::text])))
);

CREATE TABLE ab_im.authorization_policy_expiry (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    user_id bigint NOT NULL,
    policy_version bigint NOT NULL,
    due_at_ms bigint NOT NULL,
    lease_owner text,
    lease_token uuid,
    lease_expires_at_ms bigint,
    CONSTRAINT authorization_policy_expiry_policy_version_check CHECK ((policy_version > 0))
);

CREATE TABLE ab_im.channel_join_requests (
    channel_id bigint NOT NULL,
    user_id bigint NOT NULL,
    requested_at timestamp with time zone DEFAULT now() NOT NULL,
    app_id bigint DEFAULT 0 NOT NULL,
    tenant_id uuid NOT NULL
);

CREATE TABLE ab_im.channel_participants (
    channel_id bigint NOT NULL,
    user_id bigint NOT NULL,
    role character varying(32) DEFAULT 'subscriber'::character varying NOT NULL,
    admin_rights bigint DEFAULT 0 NOT NULL,
    banned_rights bigint DEFAULT 0 NOT NULL,
    inviter_id bigint,
    joined_at timestamp with time zone DEFAULT now() NOT NULL,
    banned_until timestamp with time zone,
    app_id bigint DEFAULT 0 NOT NULL,
    tenant_id uuid NOT NULL,
    CONSTRAINT ck_channel_participants_role CHECK (((role)::text = ANY (ARRAY['subscriber'::text, 'admin'::text, 'creator'::text, 'banned'::text])))
);

CREATE TABLE ab_im.channel_pts_messages (
    partition_key character varying(128) NOT NULL,
    pts bigint NOT NULL,
    app_id bigint NOT NULL,
    channel_id bigint NOT NULL,
    device_id bigint DEFAULT 0 NOT NULL,
    seq bigint DEFAULT 0 NOT NULL,
    message_data bytea NOT NULL,
    created_at bigint NOT NULL,
    pts_count integer,
    qts_count integer,
    target_device_id bigint,
    account_seq bigint,
    delivery_seq bigint,
    event_id text,
    tenant_id uuid NOT NULL
);

CREATE TABLE ab_im.channels (
    id bigint NOT NULL,
    title character varying(255) NOT NULL,
    channel_type character varying(32) NOT NULL,
    username character varying(64),
    photo_id character varying(255),
    about text,
    creator_id bigint NOT NULL,
    participant_count integer DEFAULT 0 NOT NULL,
    pts bigint DEFAULT 0 NOT NULL,
    slowmode_seconds integer DEFAULT 0 NOT NULL,
    forum_enabled boolean DEFAULT false NOT NULL,
    antispam_enabled boolean DEFAULT false NOT NULL,
    join_request_required boolean DEFAULT false NOT NULL,
    invite_link character varying(255),
    admin_rights_default bigint DEFAULT 0 NOT NULL,
    banned_rights_default bigint DEFAULT 0 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    deleted_at timestamp with time zone,
    app_id bigint DEFAULT 0 NOT NULL,
    tenant_id uuid NOT NULL,
    member_revision bigint DEFAULT 0 NOT NULL,
    revision bigint DEFAULT 0 NOT NULL,
    migrated_from_chat_id bigint,
    CONSTRAINT ck_channels_channel_type CHECK (((channel_type)::text = ANY (ARRAY['broadcast'::text, 'megagroup'::text])))
);

CREATE SEQUENCE ab_im.channels_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

ALTER SEQUENCE ab_im.channels_id_seq OWNED BY ab_im.channels.id;

CREATE TABLE ab_im.chat_participants (
    chat_id bigint NOT NULL,
    user_id bigint NOT NULL,
    role character varying(32) DEFAULT 'member'::character varying NOT NULL,
    admin_rights bigint DEFAULT 0 NOT NULL,
    banned_rights bigint DEFAULT 0 NOT NULL,
    inviter_id bigint,
    joined_at timestamp with time zone DEFAULT now() NOT NULL,
    app_id bigint DEFAULT 0 NOT NULL,
    tenant_id uuid NOT NULL,
    CONSTRAINT ck_chat_participants_role CHECK (((role)::text = ANY (ARRAY['member'::text, 'admin'::text, 'creator'::text])))
);

CREATE TABLE ab_im.chats (
    id bigint NOT NULL,
    title character varying(255) NOT NULL,
    chat_type character varying(32) DEFAULT 'private'::character varying NOT NULL,
    photo_id character varying(255),
    about text,
    creator_id bigint NOT NULL,
    participant_count integer DEFAULT 0 NOT NULL,
    max_participants integer DEFAULT 200 NOT NULL,
    admin_rights_default bigint DEFAULT 0 NOT NULL,
    banned_rights_default bigint DEFAULT 0 NOT NULL,
    pts bigint DEFAULT 0 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    deleted_at timestamp with time zone,
    app_id bigint DEFAULT 0 NOT NULL,
    tenant_id uuid NOT NULL,
    member_revision bigint DEFAULT 0 NOT NULL,
    revision bigint DEFAULT 0 NOT NULL,
    migrated_to_channel_id bigint,
    cut_message_id bigint,
    CONSTRAINT ck_chats_chat_type CHECK (((chat_type)::text = ANY (ARRAY['private'::text, 'public'::text]))),
    CONSTRAINT ck_chats_cutover_pair CHECK (((migrated_to_channel_id IS NULL) = (cut_message_id IS NULL)))
);

CREATE SEQUENCE ab_im.chats_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

ALTER SEQUENCE ab_im.chats_id_seq OWNED BY ab_im.chats.id;

CREATE TABLE ab_im.cleanup_tasks (
    id character varying(128) NOT NULL,
    partition_key character varying(128) NOT NULL,
    task_type character varying(32) NOT NULL,
    status character varying(16) DEFAULT 'pending'::character varying NOT NULL,
    confirmed_qts bigint,
    retry_count integer DEFAULT 0 NOT NULL,
    next_retry_at bigint,
    created_at bigint NOT NULL,
    updated_at bigint,
    shard_id integer DEFAULT 0 NOT NULL,
    parameters text DEFAULT ''::text NOT NULL,
    scheduled_at bigint,
    started_at bigint,
    completed_at bigint,
    error_message text
);

CREATE TABLE ab_im.delivery_msg_id_map (
    app_id bigint NOT NULL,
    user_id bigint NOT NULL,
    device_id bigint NOT NULL,
    msg_id bigint NOT NULL,
    delivery_seq bigint NOT NULL,
    created_at bigint NOT NULL,
    expires_at bigint NOT NULL
);

CREATE TABLE ab_im.delivery_outbox (
    id uuid DEFAULT mp_platform.uuid_v7() NOT NULL,
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    msg_uid uuid NOT NULL,
    recipient_user_id bigint NOT NULL,
    delivery_kind text NOT NULL,
    state text DEFAULT 'queued'::text NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    next_attempt_at timestamp with time zone DEFAULT now() NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT ck_delivery_outbox_kind CHECK ((delivery_kind = ANY (ARRAY['mailbox'::text, 'channel_notify'::text, 'host_bridge'::text]))),
    CONSTRAINT ck_delivery_outbox_state CHECK ((state = ANY (ARRAY['queued'::text, 'claimed'::text, 'delivered'::text, 'suppressed'::text, 'retry'::text, 'unknown'::text])))
);

COMMENT ON TABLE ab_im.delivery_outbox IS 'catalog:delivery_outbox R19 — AB extension: fanout uses the send-time recipient plan; suppression also leaves a receipt. Scylla: gap, see storage-parity.';

CREATE TABLE ab_im.delivery_seq_counters (
    partition_key text NOT NULL,
    shard_id integer DEFAULT 0 NOT NULL,
    counter_value bigint DEFAULT 0 NOT NULL,
    deleted_value bigint DEFAULT 0 NOT NULL,
    confirmed_value bigint DEFAULT 0 NOT NULL,
    last_update_time bigint DEFAULT 0 NOT NULL
);

CREATE TABLE ab_im.device_ids (
    device_id bigint NOT NULL,
    created_at bigint NOT NULL,
    updated_at bigint NOT NULL
);

COMMENT ON TABLE ab_im.device_ids IS 'Supporting table of catalog:im_device R19 — upstream IM protocol device id registry (formerly runtime ensure_schema, S4-C12). Scylla: gap, see storage-parity.';

CREATE TABLE ab_im.device_profile_records (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    user_id bigint NOT NULL,
    device_id bigint NOT NULL,
    platform character varying(64) NOT NULL,
    device_model character varying(256) NOT NULL,
    system_version character varying(128) NOT NULL,
    app_version character varying(128) NOT NULL,
    locale character varying(64) NOT NULL,
    capabilities text NOT NULL,
    created_at timestamp with time zone DEFAULT CURRENT_TIMESTAMP NOT NULL,
    last_seen_at timestamp with time zone DEFAULT CURRENT_TIMESTAMP NOT NULL,
    version bigint DEFAULT 1 NOT NULL,
    CONSTRAINT device_profile_records_app_id_check CHECK ((app_id > 0)),
    CONSTRAINT device_profile_records_device_id_check CHECK ((device_id > 0)),
    CONSTRAINT device_profile_records_user_id_check CHECK ((user_id > 0)),
    CONSTRAINT device_profile_records_version_check CHECK ((version > 0))
);

CREATE TABLE ab_im.device_records (
    device_id bigint NOT NULL,
    symmetric_key bytea NOT NULL,
    device_info text,
    user_id bigint,
    created_at bigint NOT NULL,
    expires_at bigint NOT NULL
);

COMMENT ON TABLE ab_im.device_records IS 'Supporting table of catalog:im_device R19 — upstream IM protocol device session key record (formerly runtime ensure_schema, S4-C12). Scylla: gap, see storage-parity.';

CREATE TABLE ab_im.device_token_endpoint_locks (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    token_type integer NOT NULL,
    app_sandbox boolean NOT NULL,
    token_hash text NOT NULL
);

CREATE TABLE ab_im.device_token_endpoint_outbox (
    event_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    token_type integer NOT NULL,
    app_sandbox boolean NOT NULL,
    token_hash text NOT NULL,
    version bigint NOT NULL,
    kind character varying(32) NOT NULL,
    created_at timestamp with time zone NOT NULL,
    status character varying(16) DEFAULT 'pending'::character varying NOT NULL,
    retry_count bigint DEFAULT 0 NOT NULL,
    next_attempt_at timestamp with time zone NOT NULL,
    lease_owner text,
    lease_token uuid,
    lease_expires_at timestamp with time zone,
    last_error text,
    delivered_at timestamp with time zone,
    CONSTRAINT device_token_endpoint_outbox_version_check CHECK ((version > 0))
);

CREATE TABLE ab_im.device_token_endpoint_owners (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    token_type integer NOT NULL,
    app_sandbox boolean NOT NULL,
    token_hash text NOT NULL,
    user_id bigint NOT NULL,
    device_id bigint NOT NULL,
    CONSTRAINT device_token_endpoint_owners_device_id_check CHECK ((device_id > 0)),
    CONSTRAINT device_token_endpoint_owners_user_id_check CHECK ((user_id > 0))
);

CREATE TABLE ab_im.device_token_endpoints (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    token_type integer NOT NULL,
    app_sandbox boolean NOT NULL,
    token_hash text NOT NULL,
    encrypted_token bytea NOT NULL,
    token_key_version bigint NOT NULL,
    encrypted_secret bytea,
    secret_key_version bigint,
    no_muted boolean NOT NULL,
    version bigint NOT NULL,
    created_at timestamp with time zone NOT NULL,
    updated_at timestamp with time zone NOT NULL,
    CONSTRAINT device_token_endpoints_app_id_check CHECK ((app_id > 0)),
    CONSTRAINT device_token_endpoints_check CHECK (((encrypted_secret IS NULL) = (secret_key_version IS NULL))),
    CONSTRAINT device_token_endpoints_secret_key_version_check CHECK (((secret_key_version IS NULL) OR (secret_key_version > 0))),
    CONSTRAINT device_token_endpoints_token_key_version_check CHECK ((token_key_version > 0)),
    CONSTRAINT device_token_endpoints_token_type_check CHECK ((token_type > 0)),
    CONSTRAINT device_token_endpoints_version_check CHECK ((version > 0))
);

CREATE TABLE ab_im.device_token_key_retirement_audit (
    event_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    key_version bigint NOT NULL,
    reference_count bigint DEFAULT 0 NOT NULL,
    created_at timestamp with time zone NOT NULL,
    CONSTRAINT device_token_key_retirement_audit_app_id_check CHECK ((app_id > 0)),
    CONSTRAINT device_token_key_retirement_audit_key_version_check CHECK ((key_version > 0)),
    CONSTRAINT device_token_key_retirement_audit_reference_count_check CHECK ((reference_count = 0))
);

CREATE TABLE ab_im.device_token_key_retirement_freeze (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    key_version bigint NOT NULL,
    generation bigint NOT NULL,
    owner text NOT NULL,
    started_at timestamp with time zone NOT NULL,
    active boolean DEFAULT true NOT NULL,
    CONSTRAINT device_token_key_retirement_freeze_app_id_check CHECK ((app_id > 0)),
    CONSTRAINT device_token_key_retirement_freeze_generation_check CHECK ((generation > 0)),
    CONSTRAINT device_token_key_retirement_freeze_key_version_check CHECK ((key_version > 0)),
    CONSTRAINT device_token_key_retirement_freeze_owner_check CHECK (((length(owner) >= 1) AND (length(owner) <= 255)))
);

CREATE TABLE ab_im.dialogs (
    app_id bigint NOT NULL,
    peer_type character varying(20) NOT NULL,
    peer_id bigint NOT NULL,
    top_message bigint DEFAULT 0,
    read_inbox_max bigint DEFAULT 0,
    unread_count integer DEFAULT 0,
    pts bigint DEFAULT 0,
    folder_id integer DEFAULT 0,
    pinned_order integer,
    notify_settings jsonb,
    notify_settings_from bigint,
    created_at timestamp with time zone DEFAULT now(),
    updated_at timestamp with time zone DEFAULT now(),
    deleted_at timestamp with time zone,
    owner_user_id bigint NOT NULL,
    tenant_id uuid NOT NULL
);

CREATE TABLE ab_im.documents (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    document_id character varying(200) NOT NULL,
    file_id uuid NOT NULL,
    decrypt_key character varying(500),
    doc_type ab_im.document_type DEFAULT 'other'::ab_im.document_type NOT NULL,
    metadata jsonb,
    description text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    deleted_at timestamp with time zone,
    app_id bigint DEFAULT 0 NOT NULL,
    creator_id bigint NOT NULL
);

CREATE TABLE ab_im.domain_inbox (
    consumer text DEFAULT 'im'::text NOT NULL,
    producer text NOT NULL,
    event_id uuid NOT NULL,
    event_type text NOT NULL,
    domain_seq bigint NOT NULL,
    ordering_key text NOT NULL,
    handler_result_hash bytea,
    reject_reason text,
    state text NOT NULL,
    received_at timestamp with time zone DEFAULT now() NOT NULL,
    applied_at timestamp with time zone,
    CONSTRAINT ck_domain_inbox_consumer CHECK ((consumer = 'im'::text)),
    CONSTRAINT ck_domain_inbox_producer CHECK ((producer = ANY (ARRAY['core'::text, 'connector'::text, 'im'::text, 'media'::text, 'runtime'::text, 'model'::text, 'billing'::text, 'memory'::text, 'collab'::text, 'governance'::text]))),
    CONSTRAINT ck_domain_inbox_state CHECK ((state = ANY (ARRAY['applied'::text, 'skipped'::text, 'rejected'::text])))
);

COMMENT ON TABLE ab_im.domain_inbox IS 'catalog:domain_inbox R10 R18 — im consumer dedup by (producer, event_id); inbox row, handler side effects and inbox_key_cursor commit in one local txn (immutable).';

CREATE TABLE ab_im.domain_outbox (
    domain text DEFAULT 'im'::text NOT NULL,
    event_id uuid DEFAULT mp_platform.uuid_v7() NOT NULL,
    domain_seq bigint NOT NULL,
    event_type text NOT NULL,
    schema_version integer DEFAULT 1 NOT NULL,
    aggregate_ref text NOT NULL,
    ordering_key text NOT NULL,
    causation_ref text,
    traceparent text,
    tenant_id uuid,
    occurred_at timestamp with time zone DEFAULT now() NOT NULL,
    payload jsonb NOT NULL,
    state text DEFAULT 'pending'::text NOT NULL,
    fanned_out_at timestamp with time zone,
    archived_at timestamp with time zone,
    CONSTRAINT ck_domain_outbox_domain CHECK ((domain = 'im'::text)),
    CONSTRAINT ck_domain_outbox_state CHECK ((state = ANY (ARRAY['pending'::text, 'fanned_out'::text, 'archived'::text])))
);

COMMENT ON TABLE ab_im.domain_outbox IS 'catalog:domain_outbox R10 R18 — im producer outbox written with the business change; per-consumer delivery in outbox_delivery (ADR-0006 revised: producer push via eventing.Deliver).';

ALTER TABLE ab_im.domain_outbox ALTER COLUMN domain_seq ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME ab_im.domain_outbox_domain_seq_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

CREATE TABLE ab_im.event_dedup (
    event_id text NOT NULL,
    expires_at bigint NOT NULL,
    created_at bigint NOT NULL
);

CREATE TABLE ab_im.external_push_failures (
    failure_id text NOT NULL,
    app_id bigint NOT NULL,
    user_id bigint NOT NULL,
    device_id bigint,
    device_ids jsonb NOT NULL,
    push_type text NOT NULL,
    provider text NOT NULL,
    provider_error text NOT NULL,
    event_id_or_msg_id text,
    attempt_count integer DEFAULT 0 NOT NULL,
    first_failed_at bigint NOT NULL,
    last_failed_at bigint NOT NULL,
    next_retry_at bigint,
    status text NOT NULL,
    last_error text,
    next_retry_at_or_status text NOT NULL,
    endpoint_identity text,
    tenant_id uuid NOT NULL,
    CONSTRAINT ck_external_push_failures_status CHECK ((status = ANY (ARRAY['pending'::text, 'retrying'::text, 'succeeded'::text, 'failed'::text])))
);

CREATE TABLE ab_im.fanout_job (
    id uuid DEFAULT mp_platform.uuid_v7() NOT NULL,
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    peer_type character varying(20) NOT NULL,
    peer_id bigint NOT NULL,
    msg_uid uuid NOT NULL,
    protocol_message_id bigint NOT NULL,
    route text NOT NULL,
    recipient_snapshot bigint[],
    snapshot_ref uuid,
    cursor integer DEFAULT 0 NOT NULL,
    state text DEFAULT 'pending'::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT ck_fanout_job_cursor CHECK ((cursor >= 0)),
    CONSTRAINT ck_fanout_job_peer_type CHECK (((peer_type)::text = ANY (ARRAY['user'::text, 'chat'::text, 'channel'::text]))),
    CONSTRAINT ck_fanout_job_route CHECK ((route = ANY (ARRAY['user'::text, 'channel'::text]))),
    CONSTRAINT ck_fanout_job_snapshot CHECK (((route <> 'user'::text) OR ((recipient_snapshot IS NULL) <> (snapshot_ref IS NULL)))),
    CONSTRAINT ck_fanout_job_state CHECK ((state = ANY (ARRAY['pending'::text, 'running'::text, 'done'::text])))
);

COMMENT ON TABLE ab_im.fanout_job IS 'Supporting table of catalog:delivery_outbox R19 — AB extension: fanout job per accepted message with the send-time recipient snapshot (F2-B 02). Scylla: gap, see storage-parity.';

CREATE TABLE ab_im.fanout_lane (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    peer_type character varying(20) NOT NULL,
    peer_id bigint NOT NULL,
    holder text,
    epoch bigint DEFAULT 0 NOT NULL,
    expires_at timestamp with time zone,
    next_message_id bigint DEFAULT 1 NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT ck_fanout_lane_peer_type CHECK (((peer_type)::text = ANY (ARRAY['user'::text, 'chat'::text, 'channel'::text])))
);

COMMENT ON TABLE ab_im.fanout_lane IS 'Supporting table of catalog:delivery_outbox R19 — AB extension: per-conversation fanout lane lease; epoch fencing token, next_message_id in order (F2-B 02). Scylla: gap, see storage-parity.';

CREATE TABLE ab_im.forum_topics (
    id bigint NOT NULL,
    channel_id bigint NOT NULL,
    title character varying(255) NOT NULL,
    icon_color integer,
    icon_emoji_id bigint,
    creator_id bigint NOT NULL,
    pinned boolean DEFAULT false NOT NULL,
    closed boolean DEFAULT false NOT NULL,
    message_count bigint DEFAULT 0 NOT NULL,
    last_message_id bigint,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    app_id bigint DEFAULT 0 NOT NULL,
    tenant_id uuid NOT NULL
);

CREATE SEQUENCE ab_im.forum_topics_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

ALTER SEQUENCE ab_im.forum_topics_id_seq OWNED BY ab_im.forum_topics.id;

CREATE TABLE ab_im.group_member_period (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    peer_type character varying(20) NOT NULL,
    peer_id bigint NOT NULL,
    user_id bigint NOT NULL,
    joined_pts bigint NOT NULL,
    left_pts bigint,
    peer_kind text DEFAULT 'human'::text NOT NULL,
    state text DEFAULT 'joined'::text NOT NULL,
    joined_at timestamp with time zone DEFAULT now() NOT NULL,
    left_at timestamp with time zone,
    CONSTRAINT ck_group_member_period_interval CHECK (((left_pts IS NULL) OR (left_pts >= joined_pts))),
    CONSTRAINT ck_group_member_period_peer_kind CHECK ((peer_kind = 'human'::text)),
    CONSTRAINT ck_group_member_period_peer_type CHECK (((peer_type)::text = ANY (ARRAY['chat'::text, 'channel'::text]))),
    CONSTRAINT ck_group_member_period_state CHECK ((state = ANY (ARRAY['joined'::text, 'left'::text, 'banned'::text])))
);

COMMENT ON TABLE ab_im.group_member_period IS 'catalog:group_member_period R19 — AB extension: member interval history (rejoin creates a new interval). Scylla: gap, see storage-parity.';

CREATE TABLE ab_im.group_migration (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    chat_id bigint NOT NULL,
    route_epoch integer NOT NULL,
    channel_id bigint NOT NULL,
    cut_message_id bigint NOT NULL,
    state text DEFAULT 'metadata_committed'::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT ck_group_migration_epoch CHECK ((route_epoch > 0)),
    CONSTRAINT ck_group_migration_state CHECK ((state = ANY (ARRAY['metadata_committed'::text, 'draining_old'::text, 'complete'::text])))
);

COMMENT ON TABLE ab_im.group_migration IS 'catalog:group_migration R19 — AB extension: chat to channel cutover (201st member short metadata txn; cut_message_id fixed; no automatic downgrade, 26 §2). Scylla: gap, see storage-parity.';

CREATE TABLE ab_im.im_message_hidden (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    user_id bigint NOT NULL,
    message_id uuid NOT NULL,
    hidden_at timestamp with time zone DEFAULT now() NOT NULL
);

COMMENT ON TABLE ab_im.im_message_hidden IS 'catalog:im_message R19 — AB extension (user decision 2026-10-27): per-user hidden message (delete for me); history reads exclude hidden msg_uids of the reader. Scylla: uak.im_message_hidden (storage-parity).';

CREATE TABLE ab_im.im_send_dedup (
    app_id bigint NOT NULL,
    sender_protocol_user_id bigint NOT NULL,
    client_message_id text NOT NULL,
    content_hash mp_platform.sha256 NOT NULL,
    msg_uid uuid NOT NULL,
    target_type character varying(64) NOT NULL,
    target_id character varying(255) NOT NULL,
    protocol_message_id integer NOT NULL,
    accepted_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT ck_im_send_dedup_client_message_id CHECK (((char_length(client_message_id) >= 1) AND (char_length(client_message_id) <= 64)))
);

COMMENT ON TABLE ab_im.im_send_dedup IS 'catalog:im_send_dedup R19 — AB extension: (app,sender,client_message_id) idempotency (client string ≤64); stable msg_uid across route changes. Scylla: gap, see storage-parity.';

CREATE TABLE ab_im.inbox_key_cursor (
    producer text NOT NULL,
    ordering_key text NOT NULL,
    last_seq bigint DEFAULT 0 NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

COMMENT ON TABLE ab_im.inbox_key_cursor IS 'catalog:inbox_key_cursor R10 R18 — im consumer order gate: last applied domain_seq per (producer, ordering_key); monotonic except audited repair.';

CREATE TABLE ab_im.moderation_keywords (
    id bigint NOT NULL,
    tenant_id uuid NOT NULL,
    keyword character varying(255) NOT NULL,
    enabled boolean DEFAULT true NOT NULL,
    version bigint DEFAULT 1 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

CREATE SEQUENCE ab_im.moderation_keywords_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

ALTER SEQUENCE ab_im.moderation_keywords_id_seq OWNED BY ab_im.moderation_keywords.id;

CREATE TABLE ab_im.moderation_report_outbox (
    event_id uuid NOT NULL,
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    report_id bigint NOT NULL,
    event_kind character varying(64) NOT NULL,
    target_type character varying(64) NOT NULL,
    target_id character varying(255),
    report_status character varying(32) NOT NULL,
    status character varying(32) NOT NULL,
    retry_count integer DEFAULT 0 NOT NULL,
    next_attempt_at_ms bigint NOT NULL,
    lease_owner character varying(255),
    lease_token uuid,
    lease_expires_at_ms bigint,
    last_error text,
    created_at_ms bigint NOT NULL,
    delivered_at_ms bigint
);

CREATE TABLE ab_im.moderation_reports (
    id bigint NOT NULL,
    tenant_id uuid NOT NULL,
    reporter_user_id bigint NOT NULL,
    target_type character varying(64) NOT NULL,
    target_id character varying(255),
    reason text,
    details jsonb,
    status character varying(32) DEFAULT 'open'::character varying NOT NULL,
    reviewed_by character varying(64),
    review_reason text,
    reviewed_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    app_id bigint DEFAULT 0 NOT NULL,
    idempotency_key character varying(64) DEFAULT ''::character varying NOT NULL
);

CREATE SEQUENCE ab_im.moderation_reports_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

ALTER SEQUENCE ab_im.moderation_reports_id_seq OWNED BY ab_im.moderation_reports.id;

CREATE TABLE ab_im.outbox_delivery (
    event_id uuid NOT NULL,
    consumer text NOT NULL,
    ordering_key text NOT NULL,
    domain_seq bigint NOT NULL,
    prev_seq_for_key bigint,
    state text DEFAULT 'pending'::text NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    next_attempt_at timestamp with time zone DEFAULT now() NOT NULL,
    last_error text,
    skip boolean DEFAULT false NOT NULL,
    replay_ref uuid,
    lease_epoch bigint DEFAULT 0 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT ck_outbox_delivery_attempts CHECK ((attempts >= 0)),
    CONSTRAINT ck_outbox_delivery_consumer CHECK ((consumer = ANY (ARRAY['core'::text, 'connector'::text, 'im'::text, 'media'::text, 'runtime'::text, 'model'::text, 'billing'::text, 'memory'::text, 'collab'::text, 'governance'::text, 'search'::text, 'analytics'::text]))),
    CONSTRAINT ck_outbox_delivery_state CHECK ((state = ANY (ARRAY['pending'::text, 'inflight'::text, 'delivered'::text, 'dead'::text])))
);

COMMENT ON TABLE ab_im.outbox_delivery IS 'catalog:outbox_delivery R10 R18 — im relay fan-out: one row per (event, subscribed consumer); lane (consumer, ordering_key, domain_seq); updates fenced by relay_lease epoch; dead→pending only via eventing.RetryDeliveries.';

CREATE TABLE ab_im.p2p_call_states (
    app_id bigint NOT NULL,
    call_id character varying(128) NOT NULL,
    caller_account_id bigint NOT NULL,
    caller_device_id bigint NOT NULL,
    targets_proto bytea NOT NULL,
    state character varying(32) NOT NULL,
    updated_at bigint NOT NULL,
    tenant_id uuid NOT NULL
);

COMMENT ON TABLE ab_im.p2p_call_states IS 'Supporting table of catalog:im_device R19 — upstream IM P2P call signalling state (feature p2p; formerly runtime ensure_schema, S4-C12). Scylla: gap, see storage-parity.';

CREATE TABLE ab_im.protocol_id_allocators (
    app_id bigint DEFAULT 0 NOT NULL,
    peer_type character varying(32) NOT NULL,
    next_id bigint NOT NULL,
    min_id bigint NOT NULL,
    max_id bigint NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT chk_protocol_id_allocator_bounds CHECK (((min_id <= next_id) AND (next_id <= (max_id + 1))))
);

CREATE TABLE ab_im.protocol_messages (
    id uuid NOT NULL,
    message_type character varying(64) NOT NULL,
    target_type character varying(64) NOT NULL,
    target_id character varying(255),
    content text NOT NULL,
    metadata jsonb,
    protocol_message_id integer,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    app_id bigint DEFAULT 0 NOT NULL,
    sender_protocol_user_id bigint DEFAULT 0 NOT NULL,
    tenant_id uuid NOT NULL,
    client_message_id text NOT NULL,
    sender_kind text DEFAULT 'human'::text NOT NULL,
    bot_identity_ref text,
    content_hash mp_platform.sha256 NOT NULL,
    content_state text DEFAULT 'live'::text NOT NULL,
    revision integer DEFAULT 0 NOT NULL,
    edited_at timestamp with time zone,
    member_revision bigint DEFAULT 0 NOT NULL,
    route_epoch integer DEFAULT 0 NOT NULL,
    is_test boolean DEFAULT false NOT NULL,
    causation_ref text,
    root_trigger_ref text,
    hop_count smallint DEFAULT 0 NOT NULL,
    origin_run_ref uuid,
    intent text DEFAULT 'none'::text NOT NULL,
    deletion_generation bigint DEFAULT 0 NOT NULL,
    tombstoned_at timestamp with time zone,
    CONSTRAINT ck_protocol_messages_bot_identity CHECK (((sender_kind = 'bot'::text) = (bot_identity_ref IS NOT NULL))),
    CONSTRAINT ck_protocol_messages_client_message_id CHECK (((char_length(client_message_id) >= 1) AND (char_length(client_message_id) <= 64))),
    CONSTRAINT ck_protocol_messages_content_state CHECK ((content_state = ANY (ARRAY['live'::text, 'tombstoned'::text]))),
    CONSTRAINT ck_protocol_messages_edited CHECK (((revision = 0) = (edited_at IS NULL))),
    CONSTRAINT ck_protocol_messages_hop_count CHECK (((hop_count >= 0) AND (hop_count <= 4))),
    CONSTRAINT ck_protocol_messages_intent CHECK ((intent = ANY (ARRAY['none'::text, 'reply'::text, 'handoff'::text]))),
    CONSTRAINT ck_protocol_messages_revision CHECK ((revision >= 0)),
    CONSTRAINT ck_protocol_messages_sender_kind CHECK ((sender_kind = ANY (ARRAY['human'::text, 'bot'::text, 'system'::text])))
);

CREATE TABLE ab_im.protocol_offline_messages (
    id uuid NOT NULL,
    payload jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    app_id bigint DEFAULT 0 NOT NULL,
    target_protocol_user_id bigint DEFAULT 0 NOT NULL,
    tenant_id uuid NOT NULL
);

CREATE TABLE ab_im.pts_counters (
    partition_key character varying(128) NOT NULL,
    shard_id integer DEFAULT 0 NOT NULL,
    counter_value bigint DEFAULT 0 NOT NULL,
    client_last_pts bigint DEFAULT 0 NOT NULL,
    client_last_date bigint DEFAULT 0 NOT NULL,
    server_deleted_pts bigint DEFAULT 0 NOT NULL,
    last_write_time bigint DEFAULT 0 NOT NULL,
    message_count bigint DEFAULT 0 NOT NULL,
    last_check_time bigint DEFAULT 0 NOT NULL,
    last_update_time bigint DEFAULT 0 NOT NULL,
    deleted_value bigint DEFAULT 0 NOT NULL,
    confirmed_value bigint DEFAULT 0 NOT NULL,
    stream_epoch integer DEFAULT 0 NOT NULL
);

CREATE TABLE ab_im.pts_messages (
    partition_key character varying(128) NOT NULL,
    pts bigint NOT NULL,
    app_id bigint NOT NULL,
    user_id bigint NOT NULL,
    device_id bigint DEFAULT 0 NOT NULL,
    seq bigint DEFAULT 0 NOT NULL,
    message_data bytea NOT NULL,
    created_at bigint NOT NULL,
    channel_id bigint DEFAULT 0 NOT NULL,
    pts_count integer,
    qts_count integer,
    target_device_id bigint,
    account_seq bigint,
    delivery_seq bigint,
    event_id text,
    tenant_id uuid NOT NULL
);

CREATE TABLE ab_im.push_progress (
    partition_key character varying(128) NOT NULL,
    last_seq bigint DEFAULT 0 NOT NULL,
    updated_at bigint NOT NULL
);

CREATE TABLE ab_im.qts_counters (
    partition_key character varying(128) NOT NULL,
    shard_id integer DEFAULT 0 NOT NULL,
    counter_value bigint DEFAULT 0 NOT NULL,
    client_last_qts bigint DEFAULT 0 NOT NULL,
    client_last_date bigint DEFAULT 0 NOT NULL,
    client_confirmed_max_qts bigint DEFAULT 0 NOT NULL,
    server_deleted_qts bigint DEFAULT 0 NOT NULL,
    last_check_time bigint DEFAULT 0 NOT NULL,
    last_update_time bigint DEFAULT 0 NOT NULL,
    deleted_value bigint DEFAULT 0 NOT NULL,
    confirmed_value bigint DEFAULT 0 NOT NULL
);

CREATE TABLE ab_im.qts_messages (
    partition_key character varying(128) NOT NULL,
    qts bigint NOT NULL,
    app_id bigint NOT NULL,
    user_id bigint NOT NULL,
    device_id bigint DEFAULT 0 NOT NULL,
    seq bigint DEFAULT 0 NOT NULL,
    message_data bytea NOT NULL,
    created_at bigint NOT NULL,
    channel_id bigint DEFAULT 0 NOT NULL,
    pts_count integer,
    qts_count integer,
    target_device_id bigint,
    account_seq bigint,
    delivery_seq bigint,
    event_id text,
    tenant_id uuid NOT NULL
);

CREATE TABLE ab_im.randoms (
    random_key text NOT NULL,
    random_value bytea NOT NULL,
    device_id bigint,
    created_at bigint NOT NULL,
    expires_at bigint NOT NULL
);

COMMENT ON TABLE ab_im.randoms IS 'Supporting table of catalog:im_auth_session R19 — upstream IM protocol handshake randoms with expiry (formerly runtime ensure_schema, S4-C12). Scylla: gap, see storage-parity.';

CREATE TABLE ab_im.relay_lease (
    partition_no integer NOT NULL,
    holder text,
    epoch bigint DEFAULT 0 NOT NULL,
    expires_at timestamp with time zone,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT ck_relay_lease_partition CHECK ((partition_no >= 0))
);

COMMENT ON TABLE ab_im.relay_lease IS 'catalog:relay_lease R10 R18 — im relay partition lease (hash(ordering_key) % partitions); epoch strictly increases on every acquisition (fencing token).';

CREATE TABLE ab_im.seq_counters (
    partition_key character varying(128) NOT NULL,
    shard_id integer DEFAULT 0 NOT NULL,
    counter_value bigint DEFAULT 0 NOT NULL,
    last_update_time bigint DEFAULT 0 NOT NULL,
    last_cleanup_time bigint DEFAULT 0 NOT NULL,
    deleted_value bigint DEFAULT 0 NOT NULL,
    confirmed_value bigint DEFAULT 0 NOT NULL
);

CREATE TABLE ab_im.seq_queue (
    id bigint NOT NULL,
    partition_key character varying(128) NOT NULL,
    seq bigint NOT NULL,
    app_id bigint NOT NULL,
    user_id bigint NOT NULL,
    device_id bigint DEFAULT 0 NOT NULL,
    message_data bytea NOT NULL,
    expires_at bigint NOT NULL,
    created_at bigint NOT NULL,
    pts_count integer,
    qts_count integer,
    target_device_id bigint,
    account_seq bigint,
    delivery_seq bigint,
    event_id text,
    tenant_id uuid NOT NULL
);

CREATE SEQUENCE ab_im.seq_queue_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

ALTER SEQUENCE ab_im.seq_queue_id_seq OWNED BY ab_im.seq_queue.id;

CREATE TABLE ab_im.tenant_app_id_mappings (
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    label character varying(128),
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    ab_app_id uuid NOT NULL,
    environment mp_platform.environment NOT NULL
);

CREATE TABLE ab_im.updates_dead_letters (
    id text NOT NULL,
    event_payload text NOT NULL,
    retry_count bigint NOT NULL,
    reason text NOT NULL,
    created_at bigint NOT NULL,
    app_id bigint NOT NULL,
    status text DEFAULT 'pending'::text NOT NULL,
    attempt_count bigint DEFAULT 0 NOT NULL,
    last_attempt_at bigint,
    next_retry_at bigint,
    resolved_at bigint,
    last_error text,
    claim_status text,
    watermark_may_have_advanced boolean DEFAULT false NOT NULL,
    delivery_seq_may_have_advanced boolean DEFAULT false NOT NULL,
    replayed_from_event_id text,
    tenant_id uuid NOT NULL,
    CONSTRAINT ck_updates_dead_letters_status CHECK ((status = ANY (ARRAY['pending'::text, 'retrying'::text, 'resolved'::text, 'terminal'::text])))
);

CREATE TABLE ab_im.user_blocked_users (
    owner_user_id bigint NOT NULL,
    blocked_user_id bigint NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    app_id bigint DEFAULT 0 NOT NULL,
    tenant_id uuid NOT NULL
);

CREATE TABLE ab_im.user_contacts (
    owner_user_id bigint NOT NULL,
    contact_user_id bigint NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    app_id bigint DEFAULT 0 NOT NULL,
    tenant_id uuid NOT NULL,
    source text DEFAULT 'native'::text NOT NULL,
    state text DEFAULT 'accepted'::text NOT NULL,
    revision bigint DEFAULT 0 NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT ck_user_contacts_source CHECK ((source = ANY (ARRAY['native'::text, 'host_mirror'::text]))),
    CONSTRAINT ck_user_contacts_state CHECK ((state = ANY (ARRAY['requested'::text, 'accepted'::text, 'declined'::text, 'removed'::text])))
);

CREATE TABLE ab_im.user_privacy_rules (
    owner_user_id bigint NOT NULL,
    privacy_key character varying(64) NOT NULL,
    rule_order integer NOT NULL,
    rule_variant character varying(64) NOT NULL,
    user_ids_json text,
    chat_ids_json text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    app_id bigint DEFAULT 0 NOT NULL,
    tenant_id uuid NOT NULL
);

ALTER TABLE ONLY ab_im.admin_logs ALTER COLUMN id SET DEFAULT nextval('ab_im.admin_logs_id_seq'::regclass);

ALTER TABLE ONLY ab_im.channels ALTER COLUMN id SET DEFAULT nextval('ab_im.channels_id_seq'::regclass);

ALTER TABLE ONLY ab_im.chats ALTER COLUMN id SET DEFAULT nextval('ab_im.chats_id_seq'::regclass);

ALTER TABLE ONLY ab_im.forum_topics ALTER COLUMN id SET DEFAULT nextval('ab_im.forum_topics_id_seq'::regclass);

ALTER TABLE ONLY ab_im.moderation_keywords ALTER COLUMN id SET DEFAULT nextval('ab_im.moderation_keywords_id_seq'::regclass);

ALTER TABLE ONLY ab_im.moderation_reports ALTER COLUMN id SET DEFAULT nextval('ab_im.moderation_reports_id_seq'::regclass);

ALTER TABLE ONLY ab_im.seq_queue ALTER COLUMN id SET DEFAULT nextval('ab_im.seq_queue_id_seq'::regclass);

ALTER TABLE ONLY ab_im.account_seq_counters
    ADD CONSTRAINT account_seq_counters_pkey PRIMARY KEY (partition_key);

ALTER TABLE ONLY ab_im.admin_logs
    ADD CONSTRAINT admin_logs_pkey PRIMARY KEY (id);

ALTER TABLE ONLY ab_im.admin_user_devices
    ADD CONSTRAINT admin_user_devices_pkey PRIMARY KEY (app_id, user_id, device_id);

ALTER TABLE ONLY ab_im.authorization_policies
    ADD CONSTRAINT authorization_policies_pkey PRIMARY KEY (tenant_id, app_id, user_id);

ALTER TABLE ONLY ab_im.authorization_policy_audit
    ADD CONSTRAINT authorization_policy_audit_pkey PRIMARY KEY (event_id);

ALTER TABLE ONLY ab_im.authorization_policy_event_outbox
    ADD CONSTRAINT authorization_policy_event_ou_tenant_id_app_id_user_id_poli_key UNIQUE (tenant_id, app_id, user_id, policy_version);

ALTER TABLE ONLY ab_im.authorization_policy_event_outbox
    ADD CONSTRAINT authorization_policy_event_outbox_pkey PRIMARY KEY (event_id);

ALTER TABLE ONLY ab_im.authorization_policy_expiry
    ADD CONSTRAINT authorization_policy_expiry_pkey PRIMARY KEY (tenant_id, app_id, user_id);

ALTER TABLE ONLY ab_im.channel_join_requests
    ADD CONSTRAINT channel_join_requests_pkey PRIMARY KEY (app_id, channel_id, user_id);

ALTER TABLE ONLY ab_im.channel_participants
    ADD CONSTRAINT channel_participants_pkey PRIMARY KEY (app_id, channel_id, user_id);

ALTER TABLE ONLY ab_im.channel_pts_messages
    ADD CONSTRAINT channel_pts_messages_pkey PRIMARY KEY (partition_key, pts);

ALTER TABLE ONLY ab_im.channels
    ADD CONSTRAINT channels_pkey PRIMARY KEY (id);

ALTER TABLE ONLY ab_im.chat_participants
    ADD CONSTRAINT chat_participants_pkey PRIMARY KEY (app_id, chat_id, user_id);

ALTER TABLE ONLY ab_im.chats
    ADD CONSTRAINT chats_pkey PRIMARY KEY (id);

ALTER TABLE ONLY ab_im.cleanup_tasks
    ADD CONSTRAINT cleanup_tasks_pkey PRIMARY KEY (id);

ALTER TABLE ONLY ab_im.delivery_msg_id_map
    ADD CONSTRAINT delivery_msg_id_map_pkey PRIMARY KEY (app_id, user_id, device_id, msg_id);

ALTER TABLE ONLY ab_im.delivery_outbox
    ADD CONSTRAINT delivery_outbox_pkey PRIMARY KEY (id);

ALTER TABLE ONLY ab_im.delivery_seq_counters
    ADD CONSTRAINT delivery_seq_counters_pkey PRIMARY KEY (partition_key);

ALTER TABLE ONLY ab_im.device_ids
    ADD CONSTRAINT device_ids_pkey PRIMARY KEY (device_id);

ALTER TABLE ONLY ab_im.device_profile_records
    ADD CONSTRAINT device_profile_records_pkey PRIMARY KEY (tenant_id, app_id, user_id, device_id);

ALTER TABLE ONLY ab_im.device_records
    ADD CONSTRAINT device_records_pkey PRIMARY KEY (device_id);

ALTER TABLE ONLY ab_im.device_token_endpoint_locks
    ADD CONSTRAINT device_token_endpoint_locks_pkey PRIMARY KEY (tenant_id, app_id, token_type, app_sandbox, token_hash);

ALTER TABLE ONLY ab_im.device_token_endpoint_outbox
    ADD CONSTRAINT device_token_endpoint_outbox_pkey PRIMARY KEY (event_id);

ALTER TABLE ONLY ab_im.device_token_endpoint_owners
    ADD CONSTRAINT device_token_endpoint_owners_pkey PRIMARY KEY (tenant_id, app_id, token_type, app_sandbox, token_hash, user_id, device_id);

ALTER TABLE ONLY ab_im.device_token_endpoints
    ADD CONSTRAINT device_token_endpoints_pkey PRIMARY KEY (tenant_id, app_id, token_type, app_sandbox, token_hash);

ALTER TABLE ONLY ab_im.device_token_key_retirement_audit
    ADD CONSTRAINT device_token_key_retirement_audit_pkey PRIMARY KEY (event_id);

ALTER TABLE ONLY ab_im.device_token_key_retirement_freeze
    ADD CONSTRAINT device_token_key_retirement_freeze_pkey PRIMARY KEY (tenant_id, app_id, key_version);

ALTER TABLE ONLY ab_im.documents
    ADD CONSTRAINT documents_document_id_key UNIQUE (document_id);

ALTER TABLE ONLY ab_im.documents
    ADD CONSTRAINT documents_pkey PRIMARY KEY (id);

ALTER TABLE ONLY ab_im.domain_inbox
    ADD CONSTRAINT domain_inbox_pkey PRIMARY KEY (consumer, producer, event_id);

ALTER TABLE ONLY ab_im.domain_outbox
    ADD CONSTRAINT domain_outbox_pkey PRIMARY KEY (domain, event_id);

ALTER TABLE ONLY ab_im.event_dedup
    ADD CONSTRAINT event_dedup_pkey PRIMARY KEY (event_id);

ALTER TABLE ONLY ab_im.external_push_failures
    ADD CONSTRAINT external_push_failures_pkey PRIMARY KEY (failure_id);

ALTER TABLE ONLY ab_im.fanout_job
    ADD CONSTRAINT fanout_job_pkey PRIMARY KEY (id);

ALTER TABLE ONLY ab_im.fanout_lane
    ADD CONSTRAINT fanout_lane_pkey PRIMARY KEY (app_id, peer_type, peer_id);

ALTER TABLE ONLY ab_im.forum_topics
    ADD CONSTRAINT forum_topics_pkey PRIMARY KEY (id);

ALTER TABLE ONLY ab_im.group_member_period
    ADD CONSTRAINT group_member_period_pkey PRIMARY KEY (app_id, peer_type, peer_id, user_id, joined_pts);

ALTER TABLE ONLY ab_im.group_migration
    ADD CONSTRAINT group_migration_pkey PRIMARY KEY (app_id, chat_id, route_epoch);

ALTER TABLE ONLY ab_im.im_message_hidden
    ADD CONSTRAINT im_message_hidden_pkey PRIMARY KEY (app_id, user_id, message_id);

ALTER TABLE ONLY ab_im.im_send_dedup
    ADD CONSTRAINT im_send_dedup_pkey PRIMARY KEY (app_id, sender_protocol_user_id, client_message_id);

ALTER TABLE ONLY ab_im.inbox_key_cursor
    ADD CONSTRAINT inbox_key_cursor_pkey PRIMARY KEY (producer, ordering_key);

ALTER TABLE ONLY ab_im.moderation_keywords
    ADD CONSTRAINT moderation_keywords_pkey PRIMARY KEY (id);

ALTER TABLE ONLY ab_im.moderation_report_outbox
    ADD CONSTRAINT moderation_report_outbox_pkey PRIMARY KEY (event_id);

ALTER TABLE ONLY ab_im.moderation_reports
    ADD CONSTRAINT moderation_reports_pkey PRIMARY KEY (id);

ALTER TABLE ONLY ab_im.outbox_delivery
    ADD CONSTRAINT outbox_delivery_pkey PRIMARY KEY (event_id, consumer);

ALTER TABLE ONLY ab_im.p2p_call_states
    ADD CONSTRAINT p2p_call_states_pkey PRIMARY KEY (app_id, call_id);

ALTER TABLE ONLY ab_im.protocol_id_allocators
    ADD CONSTRAINT protocol_id_allocators_pkey PRIMARY KEY (app_id, peer_type);

ALTER TABLE ONLY ab_im.protocol_messages
    ADD CONSTRAINT protocol_messages_pkey PRIMARY KEY (id);

ALTER TABLE ONLY ab_im.protocol_offline_messages
    ADD CONSTRAINT protocol_offline_messages_pkey PRIMARY KEY (id);

ALTER TABLE ONLY ab_im.pts_counters
    ADD CONSTRAINT pts_counters_pkey PRIMARY KEY (partition_key);

ALTER TABLE ONLY ab_im.pts_messages
    ADD CONSTRAINT pts_messages_pkey PRIMARY KEY (partition_key, pts);

ALTER TABLE ONLY ab_im.push_progress
    ADD CONSTRAINT push_progress_pkey PRIMARY KEY (partition_key);

ALTER TABLE ONLY ab_im.qts_counters
    ADD CONSTRAINT qts_counters_pkey PRIMARY KEY (partition_key);

ALTER TABLE ONLY ab_im.qts_messages
    ADD CONSTRAINT qts_messages_pkey PRIMARY KEY (partition_key, qts);

ALTER TABLE ONLY ab_im.randoms
    ADD CONSTRAINT randoms_pkey PRIMARY KEY (random_key);

ALTER TABLE ONLY ab_im.relay_lease
    ADD CONSTRAINT relay_lease_pkey PRIMARY KEY (partition_no);

ALTER TABLE ONLY ab_im.seq_counters
    ADD CONSTRAINT seq_counters_pkey PRIMARY KEY (partition_key);

ALTER TABLE ONLY ab_im.seq_queue
    ADD CONSTRAINT seq_queue_pkey PRIMARY KEY (id);

ALTER TABLE ONLY ab_im.tenant_app_id_mappings
    ADD CONSTRAINT tenant_app_id_mappings_pkey PRIMARY KEY (tenant_id, app_id);

ALTER TABLE ONLY ab_im.updates_dead_letters
    ADD CONSTRAINT updates_dead_letters_pkey PRIMARY KEY (id);

ALTER TABLE ONLY ab_im.delivery_outbox
    ADD CONSTRAINT uq_delivery_outbox__msg_recipient_kind UNIQUE (msg_uid, recipient_user_id, delivery_kind);

ALTER TABLE ONLY ab_im.fanout_job
    ADD CONSTRAINT uq_fanout_job__msg_uid UNIQUE (msg_uid);

ALTER TABLE ONLY ab_im.im_send_dedup
    ADD CONSTRAINT uq_im_send_dedup__msg_uid UNIQUE (msg_uid);

ALTER TABLE ONLY ab_im.im_send_dedup
    ADD CONSTRAINT uq_im_send_dedup__sender_target_message UNIQUE (app_id, sender_protocol_user_id, target_type, target_id, protocol_message_id);

ALTER TABLE ONLY ab_im.moderation_report_outbox
    ADD CONSTRAINT uq_moderation_report_outbox_event UNIQUE (tenant_id, app_id, report_id, event_kind);

ALTER TABLE ONLY ab_im.tenant_app_id_mappings
    ADD CONSTRAINT uq_tenant_app_id_mappings__ab_app_env UNIQUE (ab_app_id, environment);

ALTER TABLE ONLY ab_im.user_blocked_users
    ADD CONSTRAINT user_blocked_users_pkey PRIMARY KEY (app_id, owner_user_id, blocked_user_id);

ALTER TABLE ONLY ab_im.user_contacts
    ADD CONSTRAINT user_contacts_pkey PRIMARY KEY (app_id, owner_user_id, contact_user_id);

ALTER TABLE ONLY ab_im.user_privacy_rules
    ADD CONSTRAINT user_privacy_rules_pkey PRIMARY KEY (app_id, owner_user_id, privacy_key, rule_order);

CREATE INDEX idx_account_seq_shard ON ab_im.account_seq_counters USING btree (shard_id);

CREATE INDEX idx_admin_logs_app_peer ON ab_im.admin_logs USING btree (app_id, peer_id, peer_type);

CREATE INDEX idx_admin_logs_created_at ON ab_im.admin_logs USING btree (created_at);

CREATE INDEX idx_admin_user_devices_last_seen ON ab_im.admin_user_devices USING btree (last_seen_at DESC);

CREATE INDEX idx_admin_user_devices_status ON ab_im.admin_user_devices USING btree (tenant_id, status);

CREATE INDEX idx_admin_user_devices_tenant_user ON ab_im.admin_user_devices USING btree (tenant_id, user_id);

CREATE INDEX idx_authorization_policy_event_outbox_due ON ab_im.authorization_policy_event_outbox USING btree (status, next_attempt_at_ms, lease_expires_at_ms);

CREATE INDEX idx_authorization_policy_expiry_due ON ab_im.authorization_policy_expiry USING btree (due_at_ms, lease_expires_at_ms);

CREATE INDEX idx_channel_join_requests_channel_id ON ab_im.channel_join_requests USING btree (channel_id);

CREATE INDEX idx_channel_join_requests_requested_at ON ab_im.channel_join_requests USING btree (requested_at);

CREATE INDEX idx_channel_participants_app_user ON ab_im.channel_participants USING btree (app_id, user_id);

CREATE INDEX idx_channel_participants_role ON ab_im.channel_participants USING btree (role);

CREATE INDEX idx_channel_participants_user_id ON ab_im.channel_participants USING btree (user_id);

CREATE INDEX idx_channels_app_id ON ab_im.channels USING btree (app_id);

CREATE INDEX idx_channels_creator_id ON ab_im.channels USING btree (creator_id);

CREATE INDEX idx_channels_deleted_at ON ab_im.channels USING btree (deleted_at);

CREATE INDEX idx_channels_forum_enabled ON ab_im.channels USING btree (forum_enabled);

CREATE UNIQUE INDEX idx_channels_username_active ON ab_im.channels USING btree (app_id, lower((username)::text)) WHERE ((username IS NOT NULL) AND (deleted_at IS NULL));

CREATE INDEX idx_chat_participants_app_user ON ab_im.chat_participants USING btree (app_id, user_id);

CREATE INDEX idx_chat_participants_role ON ab_im.chat_participants USING btree (role);

CREATE INDEX idx_chat_participants_user_id ON ab_im.chat_participants USING btree (user_id);

CREATE INDEX idx_chats_app_id ON ab_im.chats USING btree (app_id);

CREATE INDEX idx_chats_app_id_creator ON ab_im.chats USING btree (app_id, creator_id);

CREATE INDEX idx_chats_creator_id ON ab_im.chats USING btree (creator_id);

CREATE INDEX idx_chats_deleted_at ON ab_im.chats USING btree (deleted_at);

CREATE INDEX idx_cleanup_status_created ON ab_im.cleanup_tasks USING btree (status, created_at);

CREATE INDEX idx_cleanup_tasks_shard_status ON ab_im.cleanup_tasks USING btree (shard_id, status, created_at);

CREATE INDEX idx_delivery_msg_id_map_expires_at ON ab_im.delivery_msg_id_map USING btree (expires_at);

CREATE INDEX idx_delivery_seq_shard ON ab_im.delivery_seq_counters USING btree (shard_id);

CREATE INDEX idx_device_ids_updated_at ON ab_im.device_ids USING btree (updated_at);

CREATE INDEX idx_device_profile_records_user ON ab_im.device_profile_records USING btree (tenant_id, app_id, user_id);

CREATE INDEX idx_device_records_expires_at ON ab_im.device_records USING btree (expires_at);

CREATE INDEX idx_device_records_user_id ON ab_im.device_records USING btree (user_id);

CREATE INDEX idx_device_token_endpoint_outbox_key ON ab_im.device_token_endpoint_outbox USING btree (tenant_id, app_id, token_type, app_sandbox, token_hash, created_at);

CREATE INDEX idx_device_token_endpoint_owners_lookup ON ab_im.device_token_endpoint_owners USING btree (tenant_id, app_id, user_id, device_id, token_type, app_sandbox, token_hash);

CREATE INDEX idx_device_token_endpoints_secret_key_version ON ab_im.device_token_endpoints USING btree (tenant_id, app_id, secret_key_version);

CREATE INDEX idx_device_token_endpoints_token_key_version ON ab_im.device_token_endpoints USING btree (tenant_id, app_id, token_key_version);

CREATE INDEX idx_device_token_key_retirement_audit_scope ON ab_im.device_token_key_retirement_audit USING btree (tenant_id, app_id, key_version, created_at);

CREATE INDEX idx_dialogs_folder_pinned ON ab_im.dialogs USING btree (app_id, folder_id, pinned_order) WHERE (pinned_order IS NOT NULL);

CREATE INDEX idx_dialogs_owner_user ON ab_im.dialogs USING btree (app_id, owner_user_id, peer_type, peer_id) WHERE (deleted_at IS NULL);

CREATE INDEX idx_dialogs_updated_at ON ab_im.dialogs USING btree (app_id, updated_at DESC) WHERE (deleted_at IS NULL);

CREATE INDEX idx_documents_app_id ON ab_im.documents USING btree (app_id);

CREATE INDEX idx_documents_created_at ON ab_im.documents USING btree (created_at);

CREATE INDEX idx_documents_deleted_at ON ab_im.documents USING btree (deleted_at) WHERE (deleted_at IS NULL);

CREATE INDEX idx_documents_doc_type ON ab_im.documents USING btree (doc_type);

CREATE INDEX idx_documents_document_id ON ab_im.documents USING btree (document_id);

CREATE INDEX idx_documents_file_id ON ab_im.documents USING btree (file_id);

CREATE INDEX idx_event_dedup_expires_at ON ab_im.event_dedup USING btree (expires_at);

CREATE INDEX idx_external_push_failures_due ON ab_im.external_push_failures USING btree (status, next_retry_at) WHERE (status = ANY (ARRAY['pending'::text, 'retrying'::text]));

CREATE INDEX idx_forum_topics_app_channel ON ab_im.forum_topics USING btree (app_id, channel_id);

CREATE INDEX idx_forum_topics_channel_id ON ab_im.forum_topics USING btree (channel_id);

CREATE INDEX idx_forum_topics_channel_order ON ab_im.forum_topics USING btree (channel_id, id);

CREATE INDEX idx_moderation_keywords_tenant ON ab_im.moderation_keywords USING btree (tenant_id);

CREATE INDEX idx_moderation_keywords_tenant_enabled ON ab_im.moderation_keywords USING btree (tenant_id, enabled);

CREATE UNIQUE INDEX idx_moderation_keywords_tenant_keyword_lower ON ab_im.moderation_keywords USING btree (tenant_id, lower((keyword)::text));

CREATE INDEX idx_moderation_report_outbox_due ON ab_im.moderation_report_outbox USING btree (status, next_attempt_at_ms, lease_expires_at_ms);

CREATE INDEX idx_moderation_reports_scope_created ON ab_im.moderation_reports USING btree (tenant_id, app_id, created_at DESC, id DESC);

CREATE INDEX idx_moderation_reports_tenant_created ON ab_im.moderation_reports USING btree (tenant_id, created_at DESC, id DESC);

CREATE INDEX idx_moderation_reports_tenant_reporter ON ab_im.moderation_reports USING btree (tenant_id, reporter_user_id);

CREATE INDEX idx_moderation_reports_tenant_status ON ab_im.moderation_reports USING btree (tenant_id, status);

CREATE INDEX idx_moderation_reports_tenant_target ON ab_im.moderation_reports USING btree (tenant_id, target_type, target_id);

CREATE INDEX idx_p2p_call_states_caller ON ab_im.p2p_call_states USING btree (app_id, caller_account_id, updated_at);

CREATE INDEX idx_protocol_messages_app_id ON ab_im.protocol_messages USING btree (app_id);

CREATE INDEX idx_protocol_messages_app_protocol_message_id ON ab_im.protocol_messages USING btree (app_id, protocol_message_id);

CREATE INDEX idx_protocol_messages_app_sender_protocol_user ON ab_im.protocol_messages USING btree (app_id, sender_protocol_user_id);

CREATE INDEX idx_protocol_messages_created_at ON ab_im.protocol_messages USING btree (created_at DESC);

CREATE INDEX idx_protocol_messages_history_scope ON ab_im.protocol_messages USING btree (app_id, target_type, target_id, protocol_message_id, created_at);

CREATE INDEX idx_protocol_messages_target ON ab_im.protocol_messages USING btree (target_type, target_id);

CREATE INDEX idx_protocol_offline_messages_app_target_protocol_user ON ab_im.protocol_offline_messages USING btree (app_id, target_protocol_user_id);

CREATE INDEX idx_pts_last_check ON ab_im.pts_counters USING btree (last_check_time);

CREATE INDEX idx_pts_shard ON ab_im.pts_counters USING btree (shard_id);

CREATE INDEX idx_qts_last_check ON ab_im.qts_counters USING btree (last_check_time);

CREATE INDEX idx_qts_shard ON ab_im.qts_counters USING btree (shard_id);

CREATE INDEX idx_randoms_device_id ON ab_im.randoms USING btree (device_id);

CREATE INDEX idx_randoms_expires_at ON ab_im.randoms USING btree (expires_at);

CREATE INDEX idx_seq_last_cleanup ON ab_im.seq_counters USING btree (last_cleanup_time);

CREATE INDEX idx_seq_shard ON ab_im.seq_counters USING btree (shard_id);

CREATE UNIQUE INDEX idx_tam_app_id ON ab_im.tenant_app_id_mappings USING btree (app_id);

CREATE INDEX idx_updates_dead_letters_created_at ON ab_im.updates_dead_letters USING btree (created_at);

CREATE INDEX idx_updates_dead_letters_due ON ab_im.updates_dead_letters USING btree (status, next_retry_at, created_at);

CREATE INDEX idx_user_blocked_users_blocked_user_id ON ab_im.user_blocked_users USING btree (blocked_user_id);

CREATE INDEX idx_user_contacts_contact_user_id ON ab_im.user_contacts USING btree (contact_user_id);

CREATE INDEX idx_user_privacy_rules_owner_key ON ab_im.user_privacy_rules USING btree (owner_user_id, privacy_key);

CREATE INDEX ix_delivery_outbox__due ON ab_im.delivery_outbox USING btree (next_attempt_at) WHERE (state = ANY (ARRAY['queued'::text, 'retry'::text]));

CREATE INDEX ix_domain_outbox__state_seq ON ab_im.domain_outbox USING btree (state, domain_seq) WHERE (state <> 'archived'::text);

CREATE INDEX ix_fanout_job__open ON ab_im.fanout_job USING btree (app_id, peer_type, peer_id, protocol_message_id) WHERE (state <> 'done'::text);

CREATE INDEX ix_group_member_period__user ON ab_im.group_member_period USING btree (app_id, user_id) WHERE (state = 'joined'::text);

CREATE INDEX ix_im_message_hidden__message ON ab_im.im_message_hidden USING btree (message_id);

CREATE INDEX ix_outbox_delivery__due ON ab_im.outbox_delivery USING btree (next_attempt_at) WHERE (state = 'pending'::text);

CREATE INDEX ix_outbox_delivery__lane ON ab_im.outbox_delivery USING btree (consumer, ordering_key, domain_seq);

CREATE UNIQUE INDEX uq_dialogs_owner_identity ON ab_im.dialogs USING btree (app_id, owner_user_id, peer_type, peer_id) WHERE (deleted_at IS NULL);

CREATE UNIQUE INDEX uq_domain_outbox__seq ON ab_im.domain_outbox USING btree (domain_seq);

CREATE UNIQUE INDEX uq_external_push_failures_scope ON ab_im.external_push_failures USING btree (app_id, user_id, COALESCE(device_id, (0)::bigint), push_type, COALESCE(event_id_or_msg_id, 'none'::text), provider);

CREATE UNIQUE INDEX uq_group_member_period__open ON ab_im.group_member_period USING btree (app_id, peer_type, peer_id, user_id) WHERE (state = 'joined'::text);

CREATE UNIQUE INDEX uq_moderation_reports_idempotency ON ab_im.moderation_reports USING btree (tenant_id, app_id, reporter_user_id, idempotency_key);

CREATE TRIGGER documents_updated_at_trigger BEFORE UPDATE ON ab_im.documents FOR EACH ROW EXECUTE FUNCTION ab_im.update_documents_updated_at();

CREATE TRIGGER tg_channel_join_requests_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.channel_join_requests FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.channel_join_requests ENABLE ALWAYS TRIGGER tg_channel_join_requests_tenant;

CREATE TRIGGER tg_channel_participants_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.channel_participants FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.channel_participants ENABLE ALWAYS TRIGGER tg_channel_participants_tenant;

CREATE TRIGGER tg_channel_pts_messages_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.channel_pts_messages FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.channel_pts_messages ENABLE ALWAYS TRIGGER tg_channel_pts_messages_tenant;

CREATE TRIGGER tg_channels_monotonic BEFORE UPDATE ON ab_im.channels FOR EACH ROW EXECUTE FUNCTION ab_im.guard_monotonic('pts', 'member_revision');

CREATE TRIGGER tg_channels_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.channels FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.channels ENABLE ALWAYS TRIGGER tg_channels_tenant;

CREATE TRIGGER tg_chat_participants_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.chat_participants FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.chat_participants ENABLE ALWAYS TRIGGER tg_chat_participants_tenant;

CREATE TRIGGER tg_chats_cutover_once BEFORE UPDATE ON ab_im.chats FOR EACH ROW EXECUTE FUNCTION ab_im.guard_set_once('migrated_to_channel_id', 'cut_message_id');

CREATE TRIGGER tg_chats_monotonic BEFORE UPDATE ON ab_im.chats FOR EACH ROW EXECUTE FUNCTION ab_im.guard_monotonic('pts', 'member_revision');

CREATE TRIGGER tg_chats_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.chats FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.chats ENABLE ALWAYS TRIGGER tg_chats_tenant;

CREATE TRIGGER tg_delivery_outbox_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.delivery_outbox FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.delivery_outbox ENABLE ALWAYS TRIGGER tg_delivery_outbox_tenant;

CREATE TRIGGER tg_dialogs_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.dialogs FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.dialogs ENABLE ALWAYS TRIGGER tg_dialogs_tenant;

CREATE TRIGGER tg_domain_inbox_immutable BEFORE UPDATE ON ab_im.domain_inbox FOR EACH ROW EXECUTE FUNCTION ab_im.forbid_update();

CREATE TRIGGER tg_domain_outbox_transition BEFORE UPDATE OF state ON ab_im.domain_outbox FOR EACH ROW EXECUTE FUNCTION ab_im.guard_transition('state', 'pending>fanned_out', 'fanned_out>archived');

CREATE TRIGGER tg_external_push_failures_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.external_push_failures FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.external_push_failures ENABLE ALWAYS TRIGGER tg_external_push_failures_tenant;

CREATE TRIGGER tg_fanout_job_monotonic BEFORE UPDATE ON ab_im.fanout_job FOR EACH ROW EXECUTE FUNCTION ab_im.guard_monotonic('cursor');

CREATE TRIGGER tg_fanout_job_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.fanout_job FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.fanout_job ENABLE ALWAYS TRIGGER tg_fanout_job_tenant;

CREATE TRIGGER tg_fanout_job_transition BEFORE UPDATE OF state ON ab_im.fanout_job FOR EACH ROW EXECUTE FUNCTION ab_im.guard_transition('state', 'pending>running', 'running>done', 'running>pending');

CREATE TRIGGER tg_fanout_lane_monotonic BEFORE UPDATE ON ab_im.fanout_lane FOR EACH ROW EXECUTE FUNCTION ab_im.guard_monotonic('epoch', 'next_message_id');

CREATE TRIGGER tg_fanout_lane_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.fanout_lane FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.fanout_lane ENABLE ALWAYS TRIGGER tg_fanout_lane_tenant;

CREATE TRIGGER tg_forum_topics_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.forum_topics FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.forum_topics ENABLE ALWAYS TRIGGER tg_forum_topics_tenant;

CREATE TRIGGER tg_group_member_period_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.group_member_period FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.group_member_period ENABLE ALWAYS TRIGGER tg_group_member_period_tenant;

CREATE TRIGGER tg_group_migration_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.group_migration FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.group_migration ENABLE ALWAYS TRIGGER tg_group_migration_tenant;

CREATE TRIGGER tg_group_migration_transition BEFORE UPDATE OF state ON ab_im.group_migration FOR EACH ROW EXECUTE FUNCTION ab_im.guard_transition('state', 'metadata_committed>draining_old', 'draining_old>complete');

CREATE TRIGGER tg_im_message_hidden_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.im_message_hidden FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.im_message_hidden ENABLE ALWAYS TRIGGER tg_im_message_hidden_tenant;

CREATE TRIGGER tg_im_send_dedup_immutable BEFORE UPDATE ON ab_im.im_send_dedup FOR EACH ROW EXECUTE FUNCTION ab_im.forbid_update();

CREATE TRIGGER tg_inbox_key_cursor_monotonic BEFORE UPDATE ON ab_im.inbox_key_cursor FOR EACH ROW EXECUTE FUNCTION ab_im.guard_cursor_monotonic();

CREATE TRIGGER tg_outbox_delivery_transition BEFORE UPDATE OF state ON ab_im.outbox_delivery FOR EACH ROW EXECUTE FUNCTION ab_im.guard_transition('state', 'pending>inflight', 'inflight>delivered', 'inflight>pending', 'inflight>dead', 'dead>pending');

CREATE TRIGGER tg_p2p_call_states_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.p2p_call_states FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.p2p_call_states ENABLE ALWAYS TRIGGER tg_p2p_call_states_tenant;

CREATE TRIGGER tg_protocol_messages_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.protocol_messages FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.protocol_messages ENABLE ALWAYS TRIGGER tg_protocol_messages_tenant;

CREATE TRIGGER tg_protocol_offline_messages_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.protocol_offline_messages FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.protocol_offline_messages ENABLE ALWAYS TRIGGER tg_protocol_offline_messages_tenant;

CREATE TRIGGER tg_pts_counters_epoch BEFORE UPDATE ON ab_im.pts_counters FOR EACH ROW EXECUTE FUNCTION ab_im.bump_stream_epoch_on_reset();

CREATE TRIGGER tg_pts_counters_monotonic BEFORE UPDATE ON ab_im.pts_counters FOR EACH ROW EXECUTE FUNCTION ab_im.guard_monotonic('stream_epoch');

CREATE TRIGGER tg_pts_messages_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.pts_messages FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.pts_messages ENABLE ALWAYS TRIGGER tg_pts_messages_tenant;

CREATE TRIGGER tg_qts_messages_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.qts_messages FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.qts_messages ENABLE ALWAYS TRIGGER tg_qts_messages_tenant;

CREATE TRIGGER tg_relay_lease_monotonic BEFORE UPDATE ON ab_im.relay_lease FOR EACH ROW EXECUTE FUNCTION ab_im.guard_monotonic('epoch');

CREATE TRIGGER tg_seq_queue_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.seq_queue FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.seq_queue ENABLE ALWAYS TRIGGER tg_seq_queue_tenant;

CREATE TRIGGER tg_updates_dead_letters_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.updates_dead_letters FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.updates_dead_letters ENABLE ALWAYS TRIGGER tg_updates_dead_letters_tenant;

CREATE TRIGGER tg_user_blocked_users_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.user_blocked_users FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.user_blocked_users ENABLE ALWAYS TRIGGER tg_user_blocked_users_tenant;

CREATE TRIGGER tg_user_contacts_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.user_contacts FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.user_contacts ENABLE ALWAYS TRIGGER tg_user_contacts_tenant;

CREATE TRIGGER tg_user_privacy_rules_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.user_privacy_rules FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();

ALTER TABLE ab_im.user_privacy_rules ENABLE ALWAYS TRIGGER tg_user_privacy_rules_tenant;

ALTER TABLE ONLY ab_im.channel_participants
    ADD CONSTRAINT channel_participants_channel_id_fkey FOREIGN KEY (channel_id) REFERENCES ab_im.channels(id) ON DELETE CASCADE;

ALTER TABLE ONLY ab_im.chat_participants
    ADD CONSTRAINT chat_participants_chat_id_fkey FOREIGN KEY (chat_id) REFERENCES ab_im.chats(id) ON DELETE CASCADE;

ALTER TABLE ONLY ab_im.device_token_endpoint_owners
    ADD CONSTRAINT device_token_endpoint_owners_tenant_id_app_id_token_type_a_fkey FOREIGN KEY (tenant_id, app_id, token_type, app_sandbox, token_hash) REFERENCES ab_im.device_token_endpoints(tenant_id, app_id, token_type, app_sandbox, token_hash) ON DELETE CASCADE;

ALTER TABLE ONLY ab_im.documents
    ADD CONSTRAINT documents_file_id_fkey FOREIGN KEY (file_id) REFERENCES public.files(id) ON DELETE CASCADE;

ALTER TABLE ONLY ab_im.group_migration
    ADD CONSTRAINT fk_group_migration__channel FOREIGN KEY (channel_id) REFERENCES ab_im.channels(id);

ALTER TABLE ONLY ab_im.group_migration
    ADD CONSTRAINT fk_group_migration__chat FOREIGN KEY (chat_id) REFERENCES ab_im.chats(id);

ALTER TABLE ONLY ab_im.im_message_hidden
    ADD CONSTRAINT fk_im_message_hidden__message FOREIGN KEY (message_id) REFERENCES ab_im.protocol_messages(id) ON DELETE CASCADE;

ALTER TABLE ONLY ab_im.forum_topics
    ADD CONSTRAINT forum_topics_channel_id_fkey FOREIGN KEY (channel_id) REFERENCES ab_im.channels(id) ON DELETE CASCADE;

ALTER TABLE ONLY ab_im.documents
    ADD CONSTRAINT documents_creator_id_fkey FOREIGN KEY (creator_id) REFERENCES public.users(id);

-- Row-level security (upstream 2026-10-27-100013_ab_im_rls template): rows visible / writable only for the
-- transaction tenant (SET LOCAL ab.tenant_id, TenantTx); unset tenant = no rows.
DO $$
DECLARE t record;
BEGIN
  FOR t IN
    SELECT c.relname
      FROM pg_class c
      JOIN pg_namespace n ON n.oid = c.relnamespace
      JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = 'tenant_id' AND a.attnotnull AND NOT a.attisdropped
                         AND a.atttypid = 'uuid'::regtype
     WHERE n.nspname = 'ab_im' AND c.relkind IN ('r', 'p')
     ORDER BY 1
  LOOP
    EXECUTE format('ALTER TABLE ab_im.%I ENABLE ROW LEVEL SECURITY', t.relname);
    EXECUTE format($p$CREATE POLICY p_tenant_isolation ON ab_im.%I
                     USING (tenant_id = nullif(current_setting('ab.tenant_id', true), '')::uuid)
                     WITH CHECK (tenant_id = nullif(current_setting('ab.tenant_id', true), '')::uuid)$p$, t.relname);
  END LOOP;
END $$;

