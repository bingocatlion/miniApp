-- A narrowed SDK grant must survive even when the original access-token partition expires.
ALTER TABLE mp_auth.refresh_family ADD COLUMN sdk_scopes text[];
UPDATE mp_auth.refresh_family AS f SET sdk_scopes = c.scopes
FROM mp_auth.authorization_code AS c
WHERE f.origin_code_id = c.id AND f.tenant_id = c.tenant_id
  AND f.client_id = c.client_id AND f.user_id = c.user_id AND f.device_key_id = c.device_key_id
  AND right(f.client_id, 4) = '.sdk' AND f.state = 'active' AND f.generation = 0
  AND c.state = 'consumed' AND 'offline_access' = ANY(c.scopes);
