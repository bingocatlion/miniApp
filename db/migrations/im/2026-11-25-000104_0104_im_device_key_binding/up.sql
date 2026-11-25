-- Preserve legacy reservations while recording the verified key on platform-issued IDs.
ALTER TABLE ab_im.device_ids
  ADD COLUMN device_key_id uuid UNIQUE REFERENCES mp_auth.device_key (id) ON DELETE SET NULL;

COMMENT ON COLUMN ab_im.device_ids.device_key_id IS
  'Platform device key that reserved this protocol ID. NULL retains legacy placeholders and retired keys.';
