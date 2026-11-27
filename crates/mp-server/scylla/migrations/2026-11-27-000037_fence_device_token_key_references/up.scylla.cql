-- Fence delayed lookup cleanup against a newer incarnation of the same physical token.
ALTER TABLE device_token_endpoint_key_version_lookup ADD endpoint_version bigint;
