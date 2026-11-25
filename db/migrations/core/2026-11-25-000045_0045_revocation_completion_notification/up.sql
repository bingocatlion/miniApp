-- PostgreSQL delivers NOTIFY only after the revocation transaction commits.
CREATE FUNCTION mp_auth.notify_revocation_done()
RETURNS trigger LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    IF NEW.state = 'done'
       AND NEW.reason IN ('user_banned', 'user_deleted', 'device_revoked', 'host_session_revoked',
                          'tenant_suspended', 'host_app_suspended')
       AND (TG_OP = 'INSERT' OR OLD.state IS DISTINCT FROM 'done') THEN
        PERFORM pg_notify('mp_oauth_revocation_done', NEW.id::text);
    END IF;
    RETURN NEW;
END;
$$;
REVOKE EXECUTE ON FUNCTION mp_auth.notify_revocation_done() FROM PUBLIC;

CREATE TRIGGER revocation_job_notify_done
AFTER INSERT OR UPDATE OF state ON mp_auth.revocation_job
FOR EACH ROW EXECUTE FUNCTION mp_auth.notify_revocation_done();
