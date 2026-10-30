-- Reverts 2026-10-27-100003_ab_im_messages.
DROP TABLE IF EXISTS ab_im.im_send_dedup;
ALTER TABLE ab_im.protocol_messages
  DROP CONSTRAINT IF EXISTS ck_protocol_messages_bot_identity, DROP CONSTRAINT IF EXISTS ck_protocol_messages_edited,
  DROP COLUMN IF EXISTS client_message_id, DROP COLUMN IF EXISTS sender_kind, DROP COLUMN IF EXISTS bot_identity_ref,
  DROP COLUMN IF EXISTS content_hash, DROP COLUMN IF EXISTS content_state, DROP COLUMN IF EXISTS revision,
  DROP COLUMN IF EXISTS edited_at, DROP COLUMN IF EXISTS member_revision, DROP COLUMN IF EXISTS route_epoch,
  DROP COLUMN IF EXISTS is_test, DROP COLUMN IF EXISTS causation_ref, DROP COLUMN IF EXISTS root_trigger_ref,
  DROP COLUMN IF EXISTS hop_count, DROP COLUMN IF EXISTS origin_run_ref, DROP COLUMN IF EXISTS intent,
  DROP COLUMN IF EXISTS deletion_generation, DROP COLUMN IF EXISTS tombstoned_at;
