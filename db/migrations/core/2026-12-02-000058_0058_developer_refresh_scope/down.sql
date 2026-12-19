-- Retire rotated grants before discarding the only durable record of scope narrowing.
WITH retired AS (
    UPDATE mp_auth.refresh_family
    SET state = 'revoked', revoked_reason = 'developer_scope_rollback'
    WHERE developer_scopes IS NOT NULL AND generation > 0 AND state = 'active'
    RETURNING tenant_id, id
)
UPDATE mp_auth.access_token AS a SET revoked_at = now()
FROM retired r
WHERE a.tenant_id = r.tenant_id AND a.refresh_family_id = r.id AND a.revoked_at IS NULL;
ALTER TABLE mp_auth.refresh_family DROP COLUMN developer_scopes;
