-- Keep R1 authorization-code invalidation scoped to one user's issued codes.
CREATE INDEX ix_authorization_code_issued_user_client
    ON mp_auth.authorization_code (tenant_id, user_id, client_id) WHERE state = 'issued';
