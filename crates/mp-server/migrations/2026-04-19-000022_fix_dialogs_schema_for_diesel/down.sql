-- Revert only the additive/index part.
-- We intentionally do not restore legacy dialogs schema after normalization.

DROP INDEX IF EXISTS idx_dialogs_updated_at;
DROP INDEX IF EXISTS idx_dialogs_folder_pinned;

ALTER TABLE dialogs DROP COLUMN IF EXISTS deleted_at;
ALTER TABLE dialogs DROP COLUMN IF EXISTS created_at;
ALTER TABLE dialogs DROP COLUMN IF EXISTS notify_settings_from;
