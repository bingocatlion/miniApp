-- Reverts 2026-10-27-100006_ab_im_contacts.
ALTER TABLE ab_im.user_contacts DROP COLUMN IF EXISTS source, DROP COLUMN IF EXISTS state,
  DROP COLUMN IF EXISTS revision, DROP COLUMN IF EXISTS updated_at;
