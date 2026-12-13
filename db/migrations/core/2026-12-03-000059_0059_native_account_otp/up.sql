-- Bounds native OTP lookups to the recipient's hashed scope and issue window.
CREATE INDEX ix_mfa_native_otp_subject_recent
    ON mp_auth.mfa_challenge (subject_id text_pattern_ops, created_at DESC, id DESC)
    WHERE subject_kind = 'native_login';
