DROP INDEX IF EXISTS uq_dialogs_owner_identity;

DROP INDEX IF EXISTS idx_dialogs_owner_user;

ALTER TABLE dialogs
    DROP COLUMN IF EXISTS owner_user_id;
