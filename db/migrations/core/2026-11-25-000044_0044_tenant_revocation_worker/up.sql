DROP INDEX mp_auth.ix_revocation_job_pending_host;
CREATE INDEX ix_revocation_job_pending_oauth ON mp_auth.revocation_job (id)
    WHERE state = 'pending' AND reason IN ('tenant_suspended', 'host_app_suspended');
CREATE INDEX ix_refresh_family_active_tenant ON mp_auth.refresh_family (tenant_id, id)
    WHERE state = 'active';
