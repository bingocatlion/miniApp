-- Console identity can use its own throttle subjects without reading native accounts' state.
CREATE FUNCTION mp_identity.read_console_sign_in_throttle(p_subject text)
RETURNS TABLE (failures integer, locked_until timestamptz)
LANGUAGE sql STABLE STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
    SELECT t.failures, t.locked_until
      FROM mp_auth.sign_in_throttle t
     WHERE t.subject = p_subject AND p_subject ~ '^console:mp-(dev|tenant|ops):[0-9a-f]{64}$';
$$;

CREATE FUNCTION mp_identity.write_console_sign_in_throttle(p_subject text, p_now timestamptz, p_success boolean)
RETURNS void
LANGUAGE plpgsql STRICT SECURITY DEFINER SET search_path = pg_catalog AS $$
BEGIN
    IF p_subject !~ '^console:mp-(dev|tenant|ops):[0-9a-f]{64}$' THEN
        RAISE EXCEPTION 'invalid console throttle subject' USING ERRCODE = '22023';
    END IF;
    IF p_success THEN
        DELETE FROM mp_auth.sign_in_throttle
         WHERE subject = p_subject AND (locked_until IS NULL OR locked_until <= p_now);
        RETURN;
    END IF;

    INSERT INTO mp_auth.sign_in_throttle AS current (subject, failures, locked_until, last_failed_at)
        VALUES (p_subject, 1, NULL, p_now)
    ON CONFLICT (subject) DO UPDATE
        SET failures = CASE WHEN current.locked_until IS NULL THEN least(current.failures + 1, 10) ELSE 1 END,
            locked_until = CASE WHEN current.locked_until IS NULL AND current.failures >= 9
                                THEN p_now + interval '15 minutes' END,
            last_failed_at = p_now
        WHERE current.locked_until IS NULL OR current.locked_until <= p_now;
END;
$$;

REVOKE EXECUTE ON FUNCTION mp_identity.read_console_sign_in_throttle(text),
    mp_identity.write_console_sign_in_throttle(text, timestamptz, boolean) FROM PUBLIC;
