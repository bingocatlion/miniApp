DROP TRIGGER tg_tenant_derivation_key_once ON public.tenants;
DROP FUNCTION mp_auth.keep_tenant_derivation_key();
DROP FUNCTION mp_auth.initialize_tenant_key(uuid, bytea);
