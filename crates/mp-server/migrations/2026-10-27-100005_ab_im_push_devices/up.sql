-- S4-C08 (P2-IM, 2026-10-27): retire the legacy plaintext push token stores and tighten push/device vocabularies.
--  * device_push_tokens (UakWeb plaintext token table, SqlDeviceTokenStore) and the runtime-only
--    device_push_token_records (DieselDeviceTokenRepository ensure_schema) are dropped: push endpoints live only in
--    the sealed device_token_endpoints (encrypted token + key version, ADR-0010). Both stores had no production
--    writer (registration goes through DeviceTokenRegistrationService -> device_token_endpoints).
--  * external_push_failures.status uses the catalog push_outbox vocabulary; the former 'terminal' is 'failed'
--    (next_retry_at_or_status keeps its free-text 'terminal:<reason>' detail).
--    Only failed attempts are persisted (D6, user decision 2026-10-27).
--  * admin_user_devices.status uses the catalog im_device vocabulary registered/active/revoked; presence
--    (online/offline) stays in capabilities.lifecycle_status, push revocation is a device revocation.
--  * p2p_mailbox_items.size_bytes is non-negative (F2-D).
DROP TABLE IF EXISTS ab_im.device_push_tokens;
DROP TABLE IF EXISTS device_push_token_records;

UPDATE ab_im.external_push_failures SET status = 'failed' WHERE status = 'terminal';
ALTER TABLE ab_im.external_push_failures
  ADD CONSTRAINT ck_external_push_failures_status CHECK (status IN ('pending', 'retrying', 'succeeded', 'failed'));

UPDATE ab_im.admin_user_devices
   SET status = CASE WHEN revoked_at IS NULL THEN 'active' ELSE 'revoked' END
 WHERE status NOT IN ('registered', 'active', 'revoked');
ALTER TABLE ab_im.admin_user_devices
  ADD CONSTRAINT ck_admin_user_devices_status CHECK (status::text IN ('registered'::text, 'active'::text, 'revoked'::text));

ALTER TABLE ab_im.p2p_mailbox_items
  ADD CONSTRAINT ck_p2p_mailbox_items_size_bytes_nonneg CHECK (size_bytes >= 0);
