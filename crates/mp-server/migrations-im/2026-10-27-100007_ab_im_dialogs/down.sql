-- Reverts 2026-10-27-100007_ab_im_dialogs.
DROP INDEX IF EXISTS ab_im.uq_dialogs_owner_identity;
CREATE UNIQUE INDEX uq_dialogs_owner_identity ON ab_im.dialogs USING btree (app_id, COALESCE(owner_user_id, (0)::bigint), peer_type, peer_id) WHERE (deleted_at IS NULL);
ALTER TABLE ab_im.dialogs ALTER COLUMN owner_user_id DROP NOT NULL;
