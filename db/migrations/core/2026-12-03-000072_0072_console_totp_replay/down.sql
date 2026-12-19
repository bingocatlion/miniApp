DROP FUNCTION mp_identity.verify_console_totp_step(uuid, bigint, text, uuid, timestamptz, bigint);
ALTER TABLE public.users DROP COLUMN mfa_last_step;
