-- Read the authenticator only for an unexpired challenge in the caller's own session.
CREATE FUNCTION mp_identity.load_console_step_up(
    p_tenant uuid, p_user bigint, p_sid uuid, p_audience text, p_challenge uuid, p_now timestamptz
)
RETURNS bytea
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT u.mfa_secret_enc
      FROM mp_auth.mfa_challenge c
      JOIN public.users u ON u.tenant_id=p_tenant AND u.id=p_user
     WHERE c.id=p_challenge AND c.console_tenant_id=p_tenant AND c.console_session_id=p_sid
       AND c.console_audience=p_audience AND c.subject_kind='console' AND c.subject_id=p_user::text
       AND c.method='step_up_totp' AND c.verified_at IS NULL AND c.attempts < 5 AND c.expires_at > p_now
       AND p_tenant::text=current_setting('ab.tenant_id',true)
       AND u.is_active AND u.deleted_at IS NULL AND u.mfa_enabled
       AND EXISTS (
           SELECT 1 FROM mp_identity.console_session s
           WHERE s.tenant_id=p_tenant AND s.id=p_sid AND s.user_id=p_user AND s.audience=p_audience
             AND s.mfa AND s.revoked_at IS NULL AND s.expires_at > p_now
       );
$$;

-- The caller locks the account and session in that order and rechecks the KMS envelope.
-- Share the account's last accepted RFC 6238 step with normal sign-in.
CREATE FUNCTION mp_identity.verify_console_step_up(
    p_tenant uuid, p_user bigint, p_sid uuid, p_audience text, p_challenge uuid,
    p_now timestamptz, p_step bigint
)
RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
    PERFORM 1 FROM mp_auth.mfa_challenge
     WHERE id=p_challenge AND console_tenant_id=p_tenant AND console_session_id=p_sid
       AND console_audience=p_audience AND subject_kind='console' AND subject_id=p_user::text
       AND method='step_up_totp' AND verified_at IS NULL AND attempts < 5 AND expires_at > p_now
       AND mp_identity.load_console_step_up(p_tenant,p_user,p_sid,p_audience,p_challenge,p_now) IS NOT NULL
     FOR NO KEY UPDATE;
    IF NOT FOUND THEN
        RETURN false;
    END IF;

    IF p_step >= 0 AND abs(floor(extract(epoch FROM p_now) / 30) - p_step) <= 1 THEN
        UPDATE public.users SET mfa_last_step=p_step
         WHERE tenant_id=p_tenant AND id=p_user AND (mfa_last_step IS NULL OR mfa_last_step < p_step);
        IF FOUND THEN
            UPDATE mp_auth.mfa_challenge SET verified_at=p_now WHERE id=p_challenge;
            RETURN true;
        END IF;
    END IF;
    UPDATE mp_auth.mfa_challenge SET attempts=attempts+1 WHERE id=p_challenge;
    RETURN false;
END;
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.load_console_step_up(uuid,bigint,uuid,text,uuid,timestamptz),
  mp_identity.verify_console_step_up(uuid,bigint,uuid,text,uuid,timestamptz,bigint) FROM PUBLIC;
