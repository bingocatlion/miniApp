-- Keep the Auth clock's attempt timestamp independent of the shared updated_at trigger.
ALTER TABLE mp_auth.sign_in_throttle ADD COLUMN last_failed_at timestamptz;
