-- S4-C10 (P2-IM, 2026-10-27): dialogs.owner_user_id NOT NULL. UakWeb stores a conversation-wide (shared chat/channel)
-- dialog with owner_user_id NULL and its unique identity index already folded NULL to 0
-- (COALESCE(owner_user_id, 0)). Agent Base stores that shared dialog with owner_user_id = 0 (same rows, same
-- uniqueness), so the column is NOT NULL and the identity index uses the plain column. The diesel repository maps
-- the domain `owner_user_id: None` to 0 and back (diesel_impl/dialog.rs).
UPDATE ab_im.dialogs SET owner_user_id = 0 WHERE owner_user_id IS NULL;
ALTER TABLE ab_im.dialogs ALTER COLUMN owner_user_id SET NOT NULL;
DROP INDEX IF EXISTS ab_im.uq_dialogs_owner_identity;
CREATE UNIQUE INDEX uq_dialogs_owner_identity ON ab_im.dialogs USING btree (app_id, owner_user_id, peer_type, peer_id) WHERE (deleted_at IS NULL);
