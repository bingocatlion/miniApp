-- The auth role may initialize only the key column for its current tenant.
CREATE FUNCTION mp_auth.initialize_tenant_key(p_tenant_id uuid, p_envelope bytea)
RETURNS boolean
LANGUAGE plpgsql VOLATILE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    written boolean;
BEGIN
    IF nullif(current_setting('ab.tenant_id', true), '')::uuid IS DISTINCT FROM p_tenant_id
       OR p_tenant_id = '00000000-0000-0000-0000-000000000000'::uuid THEN
        RAISE EXCEPTION 'tenant derivation key scope mismatch' USING ERRCODE = '42501';
    END IF;
    IF octet_length(p_envelope) = 0 THEN
        RAISE EXCEPTION 'tenant derivation key envelope is empty' USING ERRCODE = '23514';
    END IF;

    UPDATE public.tenants SET tenant_key_enc = p_envelope
    WHERE id = p_tenant_id AND tenant_key_enc IS NULL RETURNING true INTO written;
    RETURN coalesce(written, false);
END;
$$;
REVOKE EXECUTE ON FUNCTION mp_auth.initialize_tenant_key(uuid, bytea) FROM PUBLIC;

CREATE FUNCTION mp_auth.keep_tenant_derivation_key() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    IF OLD.tenant_key_enc IS NOT NULL AND NEW.tenant_key_enc IS DISTINCT FROM OLD.tenant_key_enc THEN
        RAISE EXCEPTION 'tenant derivation key is immutable' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END;
$$;
REVOKE EXECUTE ON FUNCTION mp_auth.keep_tenant_derivation_key() FROM PUBLIC;
CREATE TRIGGER tg_tenant_derivation_key_once BEFORE UPDATE OF tenant_key_enc ON public.tenants
    FOR EACH ROW EXECUTE FUNCTION mp_auth.keep_tenant_derivation_key();
