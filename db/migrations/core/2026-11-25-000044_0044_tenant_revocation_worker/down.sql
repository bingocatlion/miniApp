DROP INDEX mp_auth.ix_refresh_family_active_tenant;
DROP INDEX mp_auth.ix_revocation_job_pending_oauth;
CREATE INDEX ix_revocation_job_pending_host ON mp_auth.revocation_job (id)
    WHERE state = 'pending' AND reason = 'host_app_suspended';
