CREATE INDEX ix_manifest_token_expiry ON mp_dist.manifest_token (expires_at, token_hash);
CREATE INDEX ix_launch_ticket_expiry ON mp_dist.launch_ticket (expires_at, ticket_hash);
