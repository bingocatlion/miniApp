-- f2 task 2.6 (ADR-0001): P2P table statements removed from the upstream test chain; the tenant-scoped P2P tables come with the ab_im_p2p migration (f5 task 7.1).
-- Reverts 2026-10-27-100005_ab_im_push_devices (the dropped legacy plaintext token tables are not recreated).
ALTER TABLE ab_im.admin_user_devices DROP CONSTRAINT IF EXISTS ck_admin_user_devices_status;
ALTER TABLE ab_im.external_push_failures DROP CONSTRAINT IF EXISTS ck_external_push_failures_status;
