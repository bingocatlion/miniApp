-- A future reapply cannot recover the exact login time from the device's newer sessions.
WITH retired AS (
    UPDATE mp_auth.refresh_family
    SET state = 'revoked', revoked_reason = 'oidc_auth_time_rollback'
    WHERE auth_time IS NOT NULL AND 'openid' = ANY(developer_scopes) AND state = 'active'
    RETURNING tenant_id, id
)
UPDATE mp_auth.access_token AS a SET revoked_at = now()
FROM retired r
WHERE a.tenant_id = r.tenant_id AND a.refresh_family_id = r.id AND a.revoked_at IS NULL;
ALTER TABLE mp_auth.refresh_family DROP COLUMN auth_time;
ALTER TABLE mp_auth.authorization_code DROP COLUMN auth_time;
