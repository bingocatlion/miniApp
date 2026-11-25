-- The auth role can perform the cross-domain R4 update for a device it has revoked.
CREATE FUNCTION mp_auth.revoke_device_manifest_credentials(
    p_tenant_id uuid, p_host_app_id uuid, p_device_key_id uuid, p_now timestamptz
) RETURNS void LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
    IF nullif(current_setting('ab.tenant_id', true), '')::uuid IS DISTINCT FROM p_tenant_id
       OR NOT EXISTS (
           SELECT 1 FROM mp_auth.device_key
           WHERE tenant_id = p_tenant_id AND host_app_id = p_host_app_id
             AND id = p_device_key_id AND state = 'revoked'
       ) THEN
        RAISE EXCEPTION 'device manifest revocation scope mismatch' USING ERRCODE = '42501';
    END IF;

    UPDATE mp_dist.manifest_token SET revoked_at = p_now
    WHERE tenant_id = p_tenant_id AND host_app_id = p_host_app_id
      AND device_key_id = p_device_key_id AND revoked_at IS NULL;
END;
$$;
REVOKE EXECUTE ON FUNCTION mp_auth.revoke_device_manifest_credentials(uuid, uuid, uuid, timestamptz) FROM PUBLIC;
