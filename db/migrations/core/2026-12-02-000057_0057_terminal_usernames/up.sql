-- Public discovery names are independent of the existing login ID and opaque subject reference.
ALTER TABLE mp_auth.mp_user ADD COLUMN username text;
-- Build the nullable unique index first so candidate checks stay indexed throughout a large backfill.
ALTER TABLE mp_auth.mp_user ADD CONSTRAINT terminal_username_unique UNIQUE (username);

-- Trigger execution needs no additional service-table grants. The owner checks collisions across RLS scopes.
CREATE FUNCTION mp_auth.assign_terminal_username() RETURNS trigger
LANGUAGE plpgsql VOLATILE SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE
    alphabet constant text := 'abcdefghijklmnopqrstuvwxyz0123456789';
    candidate text;
    entropy bytea;
    sample integer;
    position integer;
    reserve_candidate boolean := true;
BEGIN
    IF NEW.username IS NOT NULL THEN
        RETURN NEW;
    END IF;
    IF TG_OP = 'UPDATE' THEN
        -- NULL old values exist only in this initial, atomic ALTER TABLE backfill.
        -- Its AccessExclusiveLock already excludes concurrent inserts; per-row advisory locks would exhaust shared memory.
        reserve_candidate := OLD.username IS NOT NULL;
    END IF;
    LOOP
        candidate := '';
        WHILE length(candidate) < 16 LOOP
            entropy := uuid_send(gen_random_uuid());
            FOR position IN 0..15 LOOP
                -- UUID version/variant octets contain fixed bits; use only the fully random octets.
                CONTINUE WHEN position IN (6, 8);
                sample := get_byte(entropy, position);
                -- Rejection sampling avoids modulo bias for the 36-character alphabet.
                IF sample < 252 THEN
                    candidate := candidate || substr(alphabet, (sample % 36) + 1, 1);
                END IF;
                EXIT WHEN length(candidate) = 16;
            END LOOP;
        END LOOP;
        CONTINUE WHEN candidate !~ '[a-z]' OR candidate !~ '[0-9]';
        -- Keep a candidate reserved until commit; a concurrent collision must retry after this lock.
        IF reserve_candidate THEN
            PERFORM pg_advisory_xact_lock(hashtextextended(candidate, 570057));
        END IF;
        IF NOT EXISTS (SELECT 1 FROM mp_auth.mp_user u WHERE u.username = candidate) THEN
            NEW.username := candidate;
            RETURN NEW;
        END IF;
    END LOOP;
END;
$$;
REVOKE ALL ON FUNCTION mp_auth.assign_terminal_username() FROM PUBLIC;
CREATE TRIGGER assign_terminal_username BEFORE INSERT OR UPDATE OF username ON mp_auth.mp_user
FOR EACH ROW EXECUTE FUNCTION mp_auth.assign_terminal_username();
UPDATE mp_auth.mp_user SET username = NULL WHERE username IS NULL;
ALTER TABLE mp_auth.mp_user
    ALTER COLUMN username SET NOT NULL,
    ADD CONSTRAINT terminal_username_format CHECK (username ~ '^[a-z0-9]{16}$' AND username ~ '[a-z]' AND username ~ '[0-9]');
COMMENT ON COLUMN mp_auth.mp_user.username IS 'Random 16-character public discovery name; separate from login_id and user_ref.';
COMMENT ON FUNCTION mp_auth.assign_terminal_username() IS 'Assigns random public usernames with rejection sampling and transaction-reserved collision retry.';
