-- Reverts 2026-10-27-100005_ab_im_push_devices (the dropped legacy plaintext token tables are not recreated).
ALTER TABLE ab_im.p2p_mailbox_items DROP CONSTRAINT IF EXISTS ck_p2p_mailbox_items_size_bytes_nonneg;
ALTER TABLE ab_im.admin_user_devices DROP CONSTRAINT IF EXISTS ck_admin_user_devices_status;
ALTER TABLE ab_im.external_push_failures DROP CONSTRAINT IF EXISTS ck_external_push_failures_status;
