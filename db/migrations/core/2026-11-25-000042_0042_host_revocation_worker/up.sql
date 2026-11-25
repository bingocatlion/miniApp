CREATE INDEX ix_revocation_job_pending_host ON mp_auth.revocation_job (id)
    WHERE state = 'pending' AND reason = 'host_app_suspended';
CREATE INDEX ix_refresh_family_tenant_device ON mp_auth.refresh_family (tenant_id, device_key_id, id)
    WHERE device_key_id IS NOT NULL;
CREATE INDEX ix_manifest_token_live_host ON mp_dist.manifest_token (tenant_id, host_app_id, created_at)
    WHERE revoked_at IS NULL;

-- Resolve the immutable revocation boundary from the fenced worker's pending R8 job.
CREATE FUNCTION mp_dist.revoke_host_manifest_for_job(p_job_id bigint, p_now timestamptz)
RETURNS void LANGUAGE sql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    UPDATE mp_dist.manifest_token mt SET revoked_at = p_now
    FROM mp_auth.revocation_job j
    JOIN mp_identity.host_app h ON h.tenant_id = j.tenant_id AND h.id = (j.scope ->> 'host_app_id')::uuid
    WHERE j.id = p_job_id AND j.reason = 'host_app_suspended' AND j.state = 'pending'
      AND mt.tenant_id = j.tenant_id AND mt.host_app_id = h.id
      AND mt.created_at <= j.created_at AND mt.revoked_at IS NULL;
$$;
REVOKE EXECUTE ON FUNCTION mp_dist.revoke_host_manifest_for_job(bigint,timestamptz) FROM PUBLIC;
