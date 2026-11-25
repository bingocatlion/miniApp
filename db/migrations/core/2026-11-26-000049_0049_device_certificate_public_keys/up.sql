-- Publishes only the verification coordinates of eligible platform device certificate keys.
CREATE FUNCTION mp_auth.device_certificate_public_keys(p_now timestamptz, p_kid text)
RETURNS TABLE (kid text, x text)
LANGUAGE sql STABLE SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT k.kid, k.public_jwk ->> 'x'
    FROM mp_auth.signing_key k
    WHERE k.tenant_id IS NULL AND k.alg = 'Ed25519'
      AND (p_kid IS NULL OR k.kid = p_kid)
      AND (k.state = 'current' OR (k.state = 'retired' AND k.retired_at >= p_now - interval '24 hours'))
    ORDER BY (k.state = 'current') DESC, k.kid;
$$;
REVOKE EXECUTE ON FUNCTION mp_auth.device_certificate_public_keys(timestamptz, text) FROM PUBLIC;
