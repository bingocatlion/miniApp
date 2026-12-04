ALTER TABLE mp_auth.mfa_challenge ADD COLUMN console_session_id uuid;
ALTER TABLE mp_auth.mfa_challenge ADD CONSTRAINT console_step_up_session_binding
  CHECK (method <> 'step_up_totp' OR
    (subject_kind = 'console' AND console_session_id IS NOT NULL
     AND console_tenant_id IS NOT NULL AND console_audience IS NOT NULL));
CREATE INDEX ix_mfa_step_up_session
  ON mp_auth.mfa_challenge (console_tenant_id, console_session_id, expires_at DESC)
  WHERE method='step_up_totp' AND verified_at IS NULL;

-- Serialize repeat issuances on the verified session. Its active challenge retains its deadline and attempt count.
CREATE FUNCTION mp_identity.start_console_step_up(
    p_tenant uuid, p_user bigint, p_sid uuid, p_aud text, p_now timestamptz
)
RETURNS uuid LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    challenge uuid;
BEGIN
    PERFORM 1
      FROM mp_identity.console_session s JOIN public.users u ON u.id=s.user_id AND u.tenant_id=s.tenant_id
     WHERE s.tenant_id=p_tenant AND s.id=p_sid AND s.user_id=p_user AND s.audience=p_aud
       AND s.tenant_id::text=current_setting('ab.tenant_id',true)
       AND s.revoked_at IS NULL AND s.expires_at>p_now AND s.mfa
       AND u.is_active AND u.deleted_at IS NULL AND u.mfa_enabled AND u.mfa_secret_enc IS NOT NULL
     FOR UPDATE OF s;
    IF NOT FOUND THEN
        RETURN NULL;
    END IF;

    SELECT c.id INTO challenge FROM mp_auth.mfa_challenge c
     WHERE c.console_tenant_id=p_tenant AND c.console_session_id=p_sid AND c.console_audience=p_aud
       AND c.subject_id=p_user::text AND c.subject_kind='console' AND c.method='step_up_totp'
       AND c.verified_at IS NULL AND c.expires_at>p_now
     ORDER BY c.expires_at DESC,c.id LIMIT 1;
    IF FOUND THEN
        RETURN challenge;
    END IF;

    INSERT INTO mp_auth.mfa_challenge
      (subject_kind,subject_id,method,expires_at,created_at,updated_at,
       console_tenant_id,console_session_id,console_audience)
    VALUES ('console',p_user::text,'step_up_totp',p_now+interval '5 minutes',p_now,p_now,
            p_tenant,p_sid,p_aud)
    RETURNING id INTO challenge;
    RETURN challenge;
END
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.start_console_step_up(uuid,bigint,uuid,text,timestamptz)
    FROM PUBLIC;
