DROP FUNCTION mp_identity.verify_console_recovery_code(uuid, bigint, text, uuid, timestamptz, text);
DROP FUNCTION mp_identity.locate_console_mfa_login(uuid, text, text, timestamptz);
DROP FUNCTION mp_identity.start_bound_console_mfa_challenge(uuid, bigint, text, timestamptz, text);
DROP FUNCTION mp_identity.console_mfa_login_digest(text, uuid, text, text, bytea);
ALTER TABLE mp_auth.mfa_challenge DROP COLUMN console_throttle_subject;
