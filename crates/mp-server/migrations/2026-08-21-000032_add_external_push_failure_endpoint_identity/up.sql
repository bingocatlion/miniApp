ALTER TABLE external_push_failures
    ADD COLUMN IF NOT EXISTS endpoint_identity TEXT NULL;
