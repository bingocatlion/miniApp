DROP FUNCTION mp_dist.revoke_host_manifest_for_job(bigint,timestamptz);
DROP INDEX mp_dist.ix_manifest_token_live_host;
DROP INDEX mp_auth.ix_refresh_family_tenant_device;
DROP INDEX mp_auth.ix_revocation_job_pending_host;
