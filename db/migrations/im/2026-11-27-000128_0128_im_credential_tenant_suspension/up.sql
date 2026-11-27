-- Distinguish tenant suspension only for an exact, unexpired device bearer.
CREATE FUNCTION mp_im.is_device_credential_tenant_suspended(p_digest bytea, p_now timestamptz)
RETURNS boolean
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT count(*) = 1 AND bool_and(t.state = 'suspended')
    FROM mp_auth.device_session s
    JOIN public.tenants t ON t.id = s.tenant_id
    WHERE s.token_hash = p_digest AND octet_length(p_digest) = 32
      AND s.created_at <= p_now AND s.created_at > p_now - interval '24 hours'
      AND s.expires_at > p_now;
$$;
REVOKE ALL ON FUNCTION mp_im.is_device_credential_tenant_suspended(bytea,timestamptz) FROM PUBLIC;
