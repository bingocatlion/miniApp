DROP FUNCTION mp_identity.start_console_step_up(uuid,bigint,uuid,text,timestamptz);
DELETE FROM mp_auth.mfa_challenge WHERE method='step_up_totp';
DROP INDEX mp_auth.ix_mfa_step_up_session;
ALTER TABLE mp_auth.mfa_challenge DROP CONSTRAINT console_step_up_session_binding;
ALTER TABLE mp_auth.mfa_challenge DROP COLUMN console_session_id;
