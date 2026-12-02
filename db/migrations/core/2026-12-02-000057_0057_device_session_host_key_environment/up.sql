-- The verified issuer environment is known only for newly issued sessions.
ALTER TABLE mp_auth.device_session ADD COLUMN host_key_environment mp_platform.environment;
