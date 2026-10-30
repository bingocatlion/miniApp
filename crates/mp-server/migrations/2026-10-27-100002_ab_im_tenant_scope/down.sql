-- Reverts 2026-10-27-100002_ab_im_tenant_scope.
DROP TRIGGER IF EXISTS tg_channel_join_requests_tenant ON ab_im.channel_join_requests;
ALTER TABLE ab_im.channel_join_requests DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_channel_participants_tenant ON ab_im.channel_participants;
ALTER TABLE ab_im.channel_participants DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_channel_pts_messages_tenant ON ab_im.channel_pts_messages;
ALTER TABLE ab_im.channel_pts_messages DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_channels_tenant ON ab_im.channels;
ALTER TABLE ab_im.channels DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_chat_participants_tenant ON ab_im.chat_participants;
ALTER TABLE ab_im.chat_participants DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_chats_tenant ON ab_im.chats;
ALTER TABLE ab_im.chats DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_dialogs_tenant ON ab_im.dialogs;
ALTER TABLE ab_im.dialogs DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_external_push_failures_tenant ON ab_im.external_push_failures;
ALTER TABLE ab_im.external_push_failures DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_forum_topics_tenant ON ab_im.forum_topics;
ALTER TABLE ab_im.forum_topics DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_p2p_mailbox_items_tenant ON ab_im.p2p_mailbox_items;
ALTER TABLE ab_im.p2p_mailbox_items DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_p2p_peers_tenant ON ab_im.p2p_peers;
ALTER TABLE ab_im.p2p_peers DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_protocol_messages_tenant ON ab_im.protocol_messages;
ALTER TABLE ab_im.protocol_messages DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_protocol_offline_messages_tenant ON ab_im.protocol_offline_messages;
ALTER TABLE ab_im.protocol_offline_messages DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_pts_messages_tenant ON ab_im.pts_messages;
ALTER TABLE ab_im.pts_messages DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_qts_messages_tenant ON ab_im.qts_messages;
ALTER TABLE ab_im.qts_messages DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_seq_queue_tenant ON ab_im.seq_queue;
ALTER TABLE ab_im.seq_queue DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_user_blocked_users_tenant ON ab_im.user_blocked_users;
ALTER TABLE ab_im.user_blocked_users DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_user_contacts_tenant ON ab_im.user_contacts;
ALTER TABLE ab_im.user_contacts DROP COLUMN IF EXISTS tenant_id;
DROP TRIGGER IF EXISTS tg_user_privacy_rules_tenant ON ab_im.user_privacy_rules;
ALTER TABLE ab_im.user_privacy_rules DROP COLUMN IF EXISTS tenant_id;
DROP FUNCTION IF EXISTS ab_im.derive_tenant_id();
ALTER TABLE ab_im.users DROP CONSTRAINT IF EXISTS uq_users__tenant_subject, DROP CONSTRAINT IF EXISTS ck_users_age_known_has_source,
  DROP COLUMN IF EXISTS subject_id, DROP COLUMN IF EXISTS account_kind, DROP COLUMN IF EXISTS age_band, DROP COLUMN IF EXISTS age_source,
  DROP COLUMN IF EXISTS is_test, DROP COLUMN IF EXISTS state, DROP COLUMN IF EXISTS deletion_generation, DROP COLUMN IF EXISTS revision;
DROP FUNCTION IF EXISTS ab_im.app_tenant_id(bigint);
ALTER TABLE ab_im.tenant_app_id_mappings DROP CONSTRAINT IF EXISTS uq_tenant_app_id_mappings__ab_app_env,
  DROP COLUMN IF EXISTS ab_app_id, DROP COLUMN IF EXISTS environment;
DROP FUNCTION IF EXISTS ab_im.legacy_ab_app_id(uuid, bigint);
