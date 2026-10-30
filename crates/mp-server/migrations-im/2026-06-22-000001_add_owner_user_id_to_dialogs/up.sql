ALTER TABLE dialogs
    ADD COLUMN IF NOT EXISTS owner_user_id BIGINT;

-- PostgreSQL path: promote owner_user_id into the dialog identity.
-- MySQL/SQLite migration runners may need dialect-specific rebuild scripts if
-- an existing dialogs table already has the old composite primary key.
ALTER TABLE dialogs DROP CONSTRAINT IF EXISTS dialogs_pkey;

CREATE INDEX IF NOT EXISTS idx_dialogs_owner_user
ON dialogs(app_id, owner_user_id, peer_type, peer_id)
WHERE deleted_at IS NULL;

CREATE UNIQUE INDEX IF NOT EXISTS uq_dialogs_owner_identity
ON dialogs(
    app_id,
    COALESCE(owner_user_id, 0),
    peer_type,
    peer_id
)
WHERE deleted_at IS NULL;
