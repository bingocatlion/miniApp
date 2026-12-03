-- Include synchronous R1 receipts in the existing committed revocation channel.
CREATE OR REPLACE FUNCTION mp_auth.notify_revocation_done()
RETURNS trigger LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    IF NEW.state = 'done'
       AND NEW.reason IN ('consent_revoked', 'user_banned', 'user_deleted', 'device_revoked',
                          'host_session_revoked', 'tenant_suspended', 'host_app_suspended')
       AND (TG_OP = 'INSERT' OR OLD.state IS DISTINCT FROM 'done') THEN
        PERFORM pg_notify('mp_oauth_revocation_done', NEW.id::text);
    END IF;
    RETURN NEW;
END;
$$;
