-- Revocation belongs to the account transition, including legacy writers of public.users.
CREATE FUNCTION mp_identity.revoke_disabled_account_sessions()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
    IF TG_RELID <> 'public.users'::regclass THEN
        RAISE EXCEPTION 'console account revocation requires the users table' USING ERRCODE = '42501';
    END IF;

    UPDATE mp_identity.console_session
       SET revoked_at = clock_timestamp()
     WHERE tenant_id = NEW.tenant_id AND user_id = NEW.id AND revoked_at IS NULL;
    RETURN NEW;
END;
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.revoke_disabled_account_sessions() FROM PUBLIC;

CREATE TRIGGER revoke_disabled_account_sessions
AFTER UPDATE OF is_active, deleted_at ON public.users
FOR EACH ROW WHEN ((OLD.is_active AND NOT NEW.is_active)
    OR (OLD.deleted_at IS NULL AND NEW.deleted_at IS NOT NULL))
EXECUTE FUNCTION mp_identity.revoke_disabled_account_sessions();

-- Sessions issued before this migration must also remain revoked after account restoration.
UPDATE mp_identity.console_session AS session
   SET revoked_at = statement_timestamp()
  FROM public.users AS account
 WHERE session.tenant_id = account.tenant_id AND session.user_id = account.id
   AND session.revoked_at IS NULL AND (NOT account.is_active OR account.deleted_at IS NOT NULL);
