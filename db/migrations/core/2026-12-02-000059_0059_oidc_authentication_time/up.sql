-- Preserve the verified device session's authentication time for ID tokens and later rotation.
ALTER TABLE mp_auth.authorization_code ADD COLUMN auth_time timestamptz;
ALTER TABLE mp_auth.refresh_family ADD COLUMN auth_time timestamptz;
