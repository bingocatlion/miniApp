DROP TRIGGER assign_terminal_username ON mp_auth.mp_user;
DROP FUNCTION mp_auth.assign_terminal_username();
ALTER TABLE mp_auth.mp_user DROP COLUMN username;
