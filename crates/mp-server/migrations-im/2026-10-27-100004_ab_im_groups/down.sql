-- Reverts 2026-10-27-100004_ab_im_groups.
DROP TABLE IF EXISTS ab_im.group_migration;
DROP TABLE IF EXISTS ab_im.group_member_period;
ALTER TABLE ab_im.channel_participants DROP CONSTRAINT IF EXISTS ck_channel_participants_role;
ALTER TABLE ab_im.chat_participants DROP CONSTRAINT IF EXISTS ck_chat_participants_role;
DROP TRIGGER IF EXISTS tg_channels_monotonic ON ab_im.channels;
ALTER TABLE ab_im.channels DROP CONSTRAINT IF EXISTS ck_channels_channel_type,
  DROP COLUMN IF EXISTS member_revision, DROP COLUMN IF EXISTS revision, DROP COLUMN IF EXISTS migrated_from_chat_id;
DROP TRIGGER IF EXISTS tg_chats_cutover_once ON ab_im.chats;
DROP TRIGGER IF EXISTS tg_chats_monotonic ON ab_im.chats;
ALTER TABLE ab_im.chats DROP CONSTRAINT IF EXISTS ck_chats_chat_type, DROP CONSTRAINT IF EXISTS ck_chats_cutover_pair,
  DROP COLUMN IF EXISTS member_revision, DROP COLUMN IF EXISTS revision, DROP COLUMN IF EXISTS migrated_to_channel_id,
  DROP COLUMN IF EXISTS cut_message_id;
