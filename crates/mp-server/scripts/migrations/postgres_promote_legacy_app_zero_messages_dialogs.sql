-- PostgreSQL operational migration: promote historical app_id=0 IM rows.
--
-- Usage:
--   psql "$DATABASE_URL" \
--     --set=target_app_id=12345 \
--     --file=backend/scripts/migrations/postgres_promote_legacy_app_zero_messages_dialogs.sql
--
-- Scope:
--   - protocol_messages
--   - dialogs
--
-- The script intentionally updates only app_id=0 rows. Already scoped rows are
-- left untouched so the migration can be run during a staged tenant cutover.

\if :{?target_app_id}
\else
\echo 'target_app_id psql variable is required'
\quit 2
\endif

BEGIN;

UPDATE protocol_messages
SET app_id = :target_app_id
WHERE app_id = 0
  AND :target_app_id != 0;

UPDATE dialogs
SET app_id = :target_app_id
WHERE app_id = 0
  AND :target_app_id != 0;

CREATE INDEX IF NOT EXISTS idx_protocol_messages_app_protocol_message_id
    ON protocol_messages(app_id, protocol_message_id);

CREATE INDEX IF NOT EXISTS idx_protocol_messages_app_target_created
    ON protocol_messages(app_id, target_type, target_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_dialogs_owner_user
    ON dialogs(app_id, owner_user_id, peer_type, peer_id)
    WHERE deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_dialogs_folder_pinned
    ON dialogs(app_id, folder_id, pinned_order)
    WHERE deleted_at IS NULL;

CREATE UNIQUE INDEX IF NOT EXISTS uq_dialogs_owner_identity
    ON dialogs(app_id, COALESCE(owner_user_id, 0), peer_type, peer_id)
    WHERE deleted_at IS NULL;

COMMIT;
