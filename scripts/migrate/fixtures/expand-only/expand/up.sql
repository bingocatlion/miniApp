-- expand: new table, new nullable column, column with default, concurrent index, NOT VALID check
CREATE TABLE mp_saas.foo (id uuid PRIMARY KEY, tenant_id uuid NOT NULL);
CREATE INDEX ix_foo_tenant ON mp_saas.foo (tenant_id);
ALTER TABLE mp_saas.tenant_settings ADD COLUMN note text;
ALTER TABLE mp_saas.tenant_settings ADD COLUMN flags int NOT NULL DEFAULT 0;
CREATE INDEX CONCURRENTLY ix_settings_note ON mp_saas.tenant_settings (note);
ALTER TABLE mp_saas.tenant_settings ADD CONSTRAINT ck_note CHECK (length(note) < 100) NOT VALID;
CREATE FUNCTION mp_saas.f() RETURNS void LANGUAGE plpgsql AS $$ BEGIN EXECUTE 'DROP TABLE x'; END $$;
