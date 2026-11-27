DROP INDEX mp_auth.ix_refresh_family_live_code_origin;
DROP INDEX mp_auth.ix_access_token_live_code_origin;
ALTER TABLE mp_auth.access_token DROP COLUMN origin_code_id;
