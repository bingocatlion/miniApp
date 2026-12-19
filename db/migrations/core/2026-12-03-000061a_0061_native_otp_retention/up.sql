CREATE INDEX IF NOT EXISTS ix_native_otp_expiry ON mp_auth.native_otp_challenge (expires_at, id);
