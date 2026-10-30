-- S4-C02/C03/C04 (P2-IM, 2026-10-27): tenant scope of the ab_im tables (detailed-design/db/im-alignment.md D2/D3).
-- Nothing is deployed, so each column is added, backfilled and tightened in this one migration (no expand chain).
--
-- C03 tenant_app_id_mappings: AB extension ab_app_id + environment binds one protocol app_id to exactly one
--     Agent Base app and environment; the FK to Core tenants is dropped (no cross-domain FK, README §4).
-- C04 users: AB extension columns; the FK to Core tenants is dropped.
-- C02 tenant_id uuid NOT NULL on the mirrored tables that lacked it (21 minus the retired device_push_tokens, S4-C08), backfilled from tenant_app_id_mappings by
--     app_id. updates_dead_letters gains app_id with its D-S2-03 drift fix (2026-10-27-100009) and is tightened there.
--     Writers that do not set tenant_id yet (UakWeb raw SQL paths) are covered by ab_im.derive_tenant_id(): it fills
--     tenant_id from the app_id binding and rejects a tenant_id that contradicts it or the transaction tenant
--     (SET LOCAL ab.tenant_id, TenantTx). RLS is enabled in 2026-10-27-100013 once every table exists.

-- ---------------------------------------------------------------- C03 tenant_app_id_mappings
ALTER TABLE ab_im.tenant_app_id_mappings DROP CONSTRAINT IF EXISTS tenant_app_id_mappings_tenant_id_fkey;

-- Interim binding for app_ids registered before Core app provisioning events exist (admin console, seeds):
-- deterministic per (tenant, app_id), so re-running an upsert never rebinds an app. Same derivation as the Rust
-- writer (diesel_impl/tenant_app_mapping.rs legacy_ab_app_id): first 16 bytes of sha256("ab-im-legacy-app:t:a").
CREATE OR REPLACE FUNCTION ab_im.legacy_ab_app_id(p_tenant_id uuid, p_app_id bigint)
RETURNS uuid LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
  SELECT encode(substring(sha256(convert_to('ab-im-legacy-app:' || p_tenant_id::text || ':' || p_app_id::text, 'UTF8')) FROM 1 FOR 16), 'hex')::uuid
$$;
COMMENT ON FUNCTION ab_im.legacy_ab_app_id(uuid, bigint) IS 'Interim ab_app_id for app_ids registered without a Core app provisioning event (S4-C03); replaced when Core binds the app.';

ALTER TABLE ab_im.tenant_app_id_mappings
  ADD COLUMN ab_app_id uuid,
  ADD COLUMN environment ab_platform.environment;
UPDATE ab_im.tenant_app_id_mappings
   SET ab_app_id = ab_im.legacy_ab_app_id(tenant_id, app_id), environment = 'production'
 WHERE ab_app_id IS NULL;
ALTER TABLE ab_im.tenant_app_id_mappings
  ALTER COLUMN ab_app_id SET NOT NULL,
  ALTER COLUMN environment SET NOT NULL,
  ADD CONSTRAINT uq_tenant_app_id_mappings__ab_app_env UNIQUE (ab_app_id, environment);

-- Tenant of a protocol app_id. SECURITY DEFINER: the binding is read before the transaction tenant is known
-- (TenantTx resolves it), so it must not be subject to the RLS policy of tenant_app_id_mappings.
CREATE OR REPLACE FUNCTION ab_im.app_tenant_id(p_app_id bigint)
RETURNS uuid LANGUAGE sql STABLE SECURITY DEFINER SET search_path = ab_im, pg_temp AS $$
  SELECT tenant_id FROM ab_im.tenant_app_id_mappings WHERE app_id = p_app_id
$$;
COMMENT ON FUNCTION ab_im.app_tenant_id(bigint) IS 'Tenant bound to a protocol app_id (D2); used by TenantTx and ab_im.derive_tenant_id().';

-- ---------------------------------------------------------------- C04 users
ALTER TABLE ab_im.users DROP CONSTRAINT IF EXISTS users_tenant_id_fkey;
ALTER TABLE ab_im.users
  ADD COLUMN subject_id uuid,
  ADD COLUMN account_kind text NOT NULL DEFAULT 'human' CONSTRAINT ck_users_account_kind CHECK (account_kind IN ('human')),
  ADD COLUMN age_band text NOT NULL DEFAULT 'unknown' CONSTRAINT ck_users_age_band CHECK (age_band IN ('<14', '14-17', '>=18', 'unknown')),
  ADD COLUMN age_source text CONSTRAINT ck_users_age_source CHECK (age_source IN ('self', 'host', 'verified')),
  ADD COLUMN is_test boolean NOT NULL DEFAULT false,
  ADD COLUMN state text NOT NULL DEFAULT 'active' CONSTRAINT ck_users_state CHECK (state IN ('active', 'suspended', 'erasing', 'tombstoned')),
  ADD COLUMN deletion_generation bigint NOT NULL DEFAULT 0,
  ADD COLUMN revision bigint NOT NULL DEFAULT 0;
-- Existing accounts have no Core identity mapping yet: each gets its own subject (Core adopts it on first mapping).
UPDATE ab_im.users SET subject_id = ab_platform.uuid_v7(created_at) WHERE subject_id IS NULL;
ALTER TABLE ab_im.users
  ALTER COLUMN subject_id SET NOT NULL,
  ADD CONSTRAINT uq_users__tenant_subject UNIQUE (tenant_id, subject_id),
  ADD CONSTRAINT ck_users_age_known_has_source CHECK (age_band = 'unknown' OR age_source IS NOT NULL);

-- ---------------------------------------------------------------- C02 tenant_id on the app-scoped tables
CREATE OR REPLACE FUNCTION ab_im.derive_tenant_id()
RETURNS trigger LANGUAGE plpgsql SET search_path = ab_im, pg_temp AS $$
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


ALTER TABLE ab_im.channel_join_requests ADD COLUMN tenant_id uuid;
UPDATE ab_im.channel_join_requests x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.channel_join_requests ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_channel_join_requests_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.channel_join_requests FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.channel_join_requests ENABLE ALWAYS TRIGGER tg_channel_join_requests_tenant;

ALTER TABLE ab_im.channel_participants ADD COLUMN tenant_id uuid;
UPDATE ab_im.channel_participants x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.channel_participants ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_channel_participants_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.channel_participants FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.channel_participants ENABLE ALWAYS TRIGGER tg_channel_participants_tenant;

ALTER TABLE ab_im.channel_pts_messages ADD COLUMN tenant_id uuid;
UPDATE ab_im.channel_pts_messages x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.channel_pts_messages ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_channel_pts_messages_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.channel_pts_messages FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.channel_pts_messages ENABLE ALWAYS TRIGGER tg_channel_pts_messages_tenant;

ALTER TABLE ab_im.channels ADD COLUMN tenant_id uuid;
UPDATE ab_im.channels x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.channels ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_channels_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.channels FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.channels ENABLE ALWAYS TRIGGER tg_channels_tenant;

ALTER TABLE ab_im.chat_participants ADD COLUMN tenant_id uuid;
UPDATE ab_im.chat_participants x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.chat_participants ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_chat_participants_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.chat_participants FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.chat_participants ENABLE ALWAYS TRIGGER tg_chat_participants_tenant;

ALTER TABLE ab_im.chats ADD COLUMN tenant_id uuid;
UPDATE ab_im.chats x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.chats ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_chats_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.chats FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.chats ENABLE ALWAYS TRIGGER tg_chats_tenant;


ALTER TABLE ab_im.dialogs ADD COLUMN tenant_id uuid;
UPDATE ab_im.dialogs x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.dialogs ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_dialogs_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.dialogs FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.dialogs ENABLE ALWAYS TRIGGER tg_dialogs_tenant;

ALTER TABLE ab_im.external_push_failures ADD COLUMN tenant_id uuid;
UPDATE ab_im.external_push_failures x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.external_push_failures ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_external_push_failures_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.external_push_failures FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.external_push_failures ENABLE ALWAYS TRIGGER tg_external_push_failures_tenant;

ALTER TABLE ab_im.forum_topics ADD COLUMN tenant_id uuid;
UPDATE ab_im.forum_topics x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.forum_topics ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_forum_topics_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.forum_topics FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.forum_topics ENABLE ALWAYS TRIGGER tg_forum_topics_tenant;

ALTER TABLE ab_im.p2p_mailbox_items ADD COLUMN tenant_id uuid;
UPDATE ab_im.p2p_mailbox_items x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.p2p_mailbox_items ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_p2p_mailbox_items_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.p2p_mailbox_items FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.p2p_mailbox_items ENABLE ALWAYS TRIGGER tg_p2p_mailbox_items_tenant;

ALTER TABLE ab_im.p2p_peers ADD COLUMN tenant_id uuid;
UPDATE ab_im.p2p_peers x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.p2p_peers ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_p2p_peers_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.p2p_peers FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.p2p_peers ENABLE ALWAYS TRIGGER tg_p2p_peers_tenant;

ALTER TABLE ab_im.protocol_messages ADD COLUMN tenant_id uuid;
UPDATE ab_im.protocol_messages x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.protocol_messages ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_protocol_messages_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.protocol_messages FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.protocol_messages ENABLE ALWAYS TRIGGER tg_protocol_messages_tenant;

ALTER TABLE ab_im.protocol_offline_messages ADD COLUMN tenant_id uuid;
UPDATE ab_im.protocol_offline_messages x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.protocol_offline_messages ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_protocol_offline_messages_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.protocol_offline_messages FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.protocol_offline_messages ENABLE ALWAYS TRIGGER tg_protocol_offline_messages_tenant;

ALTER TABLE ab_im.pts_messages ADD COLUMN tenant_id uuid;
UPDATE ab_im.pts_messages x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.pts_messages ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_pts_messages_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.pts_messages FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.pts_messages ENABLE ALWAYS TRIGGER tg_pts_messages_tenant;

ALTER TABLE ab_im.qts_messages ADD COLUMN tenant_id uuid;
UPDATE ab_im.qts_messages x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.qts_messages ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_qts_messages_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.qts_messages FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.qts_messages ENABLE ALWAYS TRIGGER tg_qts_messages_tenant;

ALTER TABLE ab_im.seq_queue ADD COLUMN tenant_id uuid;
UPDATE ab_im.seq_queue x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.seq_queue ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_seq_queue_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.seq_queue FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.seq_queue ENABLE ALWAYS TRIGGER tg_seq_queue_tenant;

ALTER TABLE ab_im.user_blocked_users ADD COLUMN tenant_id uuid;
UPDATE ab_im.user_blocked_users x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.user_blocked_users ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_user_blocked_users_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.user_blocked_users FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.user_blocked_users ENABLE ALWAYS TRIGGER tg_user_blocked_users_tenant;

ALTER TABLE ab_im.user_contacts ADD COLUMN tenant_id uuid;
UPDATE ab_im.user_contacts x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.user_contacts ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_user_contacts_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.user_contacts FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.user_contacts ENABLE ALWAYS TRIGGER tg_user_contacts_tenant;

ALTER TABLE ab_im.user_privacy_rules ADD COLUMN tenant_id uuid;
UPDATE ab_im.user_privacy_rules x SET tenant_id = m.tenant_id FROM ab_im.tenant_app_id_mappings m WHERE m.app_id = x.app_id AND x.tenant_id IS NULL;
ALTER TABLE ab_im.user_privacy_rules ALTER COLUMN tenant_id SET NOT NULL;
CREATE TRIGGER tg_user_privacy_rules_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.user_privacy_rules FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.user_privacy_rules ENABLE ALWAYS TRIGGER tg_user_privacy_rules_tenant;
