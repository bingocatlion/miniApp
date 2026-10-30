-- NOTE: This migration is logically irreversible without pre-migration UUID backups.
-- The down migration intentionally fails fast to prevent data corruption.

DO $$
BEGIN
    RAISE EXCEPTION 'Irreversible migration: users.id BIGINT -> UUID cannot be reconstructed safely.';
END $$;
