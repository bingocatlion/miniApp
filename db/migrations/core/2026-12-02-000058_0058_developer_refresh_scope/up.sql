-- Preserve the developer grant through rotation and authorization-code retention.
ALTER TABLE mp_auth.refresh_family ADD COLUMN developer_scopes text[];

UPDATE mp_auth.refresh_family AS f
SET developer_scopes = ARRAY(
    SELECT requested.scope FROM unnest(c.scopes) AS requested(scope)
    LEFT JOIN mp_auth.scope_catalog s ON s.scope = requested.scope
    WHERE NOT coalesce(s.reconfirm_each_time, false)
    ORDER BY requested.scope
)
FROM mp_auth.authorization_code AS c
JOIN mp_auth.oauth_client AS client ON client.tenant_id = c.tenant_id AND client.client_id = c.client_id
WHERE f.origin_code_id = c.id AND f.tenant_id = c.tenant_id
  AND f.client_id = c.client_id AND f.user_id = c.user_id AND f.device_key_id = c.device_key_id
  AND right(f.client_id, 4) <> '.sdk' AND f.state = 'active' AND f.generation = 0
  AND c.state = 'consumed' AND 'offline_access' = ANY(c.scopes);
