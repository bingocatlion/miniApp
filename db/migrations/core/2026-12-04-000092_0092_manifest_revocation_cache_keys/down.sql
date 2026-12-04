CREATE OR REPLACE FUNCTION mp_auth.revoke_device_manifest_credentials(
    p_tenant_id uuid, p_host_app_id uuid, p_device_key_id uuid, p_now timestamptz
) RETURNS void LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
    IF nullif(current_setting('ab.tenant_id', true), '')::uuid IS DISTINCT FROM p_tenant_id
       OR NOT EXISTS (
           SELECT 1 FROM mp_auth.device_key
           WHERE tenant_id = p_tenant_id AND host_app_id = p_host_app_id AND id = p_device_key_id
       ) THEN
        RAISE EXCEPTION 'device manifest revocation scope mismatch' USING ERRCODE = '42501';
    END IF;

    UPDATE mp_dist.manifest_token SET revoked_at = p_now
    WHERE tenant_id = p_tenant_id AND host_app_id = p_host_app_id
      AND device_key_id = p_device_key_id AND revoked_at IS NULL;
END;
$$;
DROP FUNCTION mp_auth.revoke_device_manifest_cache_keys(uuid, uuid, uuid, timestamptz);

CREATE OR REPLACE FUNCTION mp_dist.revoke_host_manifest_for_job(p_job_id bigint, p_now timestamptz)
RETURNS void LANGUAGE sql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    UPDATE mp_dist.manifest_token mt SET revoked_at = p_now
    FROM mp_auth.revocation_job j
    JOIN mp_identity.host_app h ON h.tenant_id = j.tenant_id AND h.id = (j.scope ->> 'host_app_id')::uuid
    WHERE j.id = p_job_id AND j.reason = 'host_app_suspended' AND j.state = 'pending'
      AND mt.tenant_id = j.tenant_id AND mt.host_app_id = h.id
      AND mt.created_at <= j.created_at AND mt.revoked_at IS NULL;
$$;
DROP FUNCTION mp_dist.revoke_host_manifest_cache_keys_for_job(bigint, timestamptz);
