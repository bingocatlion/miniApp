-- S4-C06/C07 (P2-IM, 2026-10-27): chats/channels AB extension columns, value CHECKs (AB tightening), monotonic
-- and set-once guards, member interval history (group_member_period) and the chat -> channel cutover record
-- (group_migration). 201st member: CutoverGroup creates the channel, sets the cutover pointers once and writes
-- group_migration in one short transaction (DieselChatRepository::cutover_to_channel); no automatic downgrade.

ALTER TABLE ab_im.chats
  ADD COLUMN member_revision bigint NOT NULL DEFAULT 0,
  ADD COLUMN revision bigint NOT NULL DEFAULT 0,
  ADD COLUMN migrated_to_channel_id bigint,
  ADD COLUMN cut_message_id bigint,
  ADD CONSTRAINT ck_chats_chat_type CHECK (chat_type::text IN ('private'::text, 'public'::text)),
  ADD CONSTRAINT ck_chats_cutover_pair CHECK ((migrated_to_channel_id IS NULL) = (cut_message_id IS NULL));
CREATE TRIGGER tg_chats_monotonic BEFORE UPDATE ON ab_im.chats FOR EACH ROW
  EXECUTE FUNCTION ab_platform.guard_monotonic('pts', 'member_revision');
CREATE TRIGGER tg_chats_cutover_once BEFORE UPDATE ON ab_im.chats FOR EACH ROW
  EXECUTE FUNCTION ab_im.guard_set_once('migrated_to_channel_id', 'cut_message_id');

ALTER TABLE ab_im.channels
  ADD COLUMN member_revision bigint NOT NULL DEFAULT 0,
  ADD COLUMN revision bigint NOT NULL DEFAULT 0,
  ADD COLUMN migrated_from_chat_id bigint,
  ADD CONSTRAINT ck_channels_channel_type CHECK (channel_type::text IN ('broadcast'::text, 'megagroup'::text));
CREATE TRIGGER tg_channels_monotonic BEFORE UPDATE ON ab_im.channels FOR EACH ROW
  EXECUTE FUNCTION ab_platform.guard_monotonic('pts', 'member_revision');

ALTER TABLE ab_im.chat_participants
  ADD CONSTRAINT ck_chat_participants_role CHECK (role::text IN ('member'::text, 'admin'::text, 'creator'::text));
ALTER TABLE ab_im.channel_participants
  ADD CONSTRAINT ck_channel_participants_role CHECK (role::text IN ('subscriber'::text, 'admin'::text, 'creator'::text, 'banned'::text));

-- AB extension: member interval history (rejoin creates a new interval); current membership stays in
-- chat_participants/channel_participants. History visibility of a member = the union of its intervals.
CREATE TABLE ab_im.group_member_period (
  tenant_id                uuid NOT NULL,
  app_id                   bigint NOT NULL,
  peer_type                character varying(20) NOT NULL CONSTRAINT ck_group_member_period_peer_type CHECK (peer_type::text IN ('chat'::text, 'channel'::text)),
  peer_id                  bigint NOT NULL,
  user_id                  bigint NOT NULL,
  joined_pts               bigint NOT NULL,
  left_pts                 bigint,
  peer_kind                text NOT NULL DEFAULT 'human' CONSTRAINT ck_group_member_period_peer_kind CHECK (peer_kind IN ('human')),
  state                    text NOT NULL DEFAULT 'joined' CONSTRAINT ck_group_member_period_state CHECK (state IN ('joined', 'left', 'banned')),
  joined_at                timestamp with time zone NOT NULL DEFAULT now(),
  left_at                  timestamp with time zone,
  PRIMARY KEY (app_id, peer_type, peer_id, user_id, joined_pts),
  CONSTRAINT ck_group_member_period_interval CHECK (left_pts IS NULL OR left_pts >= joined_pts)
);
COMMENT ON TABLE ab_im.group_member_period IS 'catalog:group_member_period R19 — AB extension: member interval history (rejoin creates a new interval). Scylla: gap, see storage-parity.';
CREATE UNIQUE INDEX uq_group_member_period__open ON ab_im.group_member_period (app_id, peer_type, peer_id, user_id) WHERE state = 'joined';
CREATE INDEX ix_group_member_period__user ON ab_im.group_member_period (app_id, user_id) WHERE state = 'joined';
CREATE TRIGGER tg_group_member_period_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.group_member_period
  FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.group_member_period ENABLE ALWAYS TRIGGER tg_group_member_period_tenant;

CREATE TABLE ab_im.group_migration (
  tenant_id                uuid NOT NULL,
  app_id                   bigint NOT NULL,
  chat_id                  bigint NOT NULL CONSTRAINT fk_group_migration__chat REFERENCES ab_im.chats (id),
  route_epoch              integer NOT NULL CONSTRAINT ck_group_migration_epoch CHECK (route_epoch > 0),
  channel_id               bigint NOT NULL CONSTRAINT fk_group_migration__channel REFERENCES ab_im.channels (id),
  cut_message_id           bigint NOT NULL,
  state                    text NOT NULL DEFAULT 'metadata_committed' CONSTRAINT ck_group_migration_state
                             CHECK (state IN ('metadata_committed', 'draining_old', 'complete')),
  created_at               timestamp with time zone NOT NULL DEFAULT now(),
  updated_at               timestamp with time zone NOT NULL DEFAULT now(),
  PRIMARY KEY (app_id, chat_id, route_epoch)
);
COMMENT ON TABLE ab_im.group_migration IS 'catalog:group_migration R19 — AB extension: chat to channel cutover (201st member short metadata txn; cut_message_id fixed; no automatic downgrade, 26 §2). Scylla: gap, see storage-parity.';
CREATE TRIGGER tg_group_migration_transition BEFORE UPDATE OF state ON ab_im.group_migration FOR EACH ROW
  EXECUTE FUNCTION ab_platform.guard_transition('state', 'metadata_committed>draining_old', 'draining_old>complete');
CREATE TRIGGER tg_group_migration_tenant BEFORE INSERT OR UPDATE OF app_id, tenant_id ON ab_im.group_migration
  FOR EACH ROW EXECUTE FUNCTION ab_im.derive_tenant_id();
ALTER TABLE ab_im.group_migration ENABLE ALWAYS TRIGGER tg_group_migration_tenant;
