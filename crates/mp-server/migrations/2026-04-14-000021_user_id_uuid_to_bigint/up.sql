-- Migrate business user identifiers from UUID to BIGINT.
-- This migration is intentionally conservative and keeps tenant UUID untouched.

BEGIN;

-- 0) Pre-drop FK constraints that reference users(id UUID).
ALTER TABLE IF EXISTS documents DROP CONSTRAINT IF EXISTS documents_creator_id_fkey;
ALTER TABLE IF EXISTS files DROP CONSTRAINT IF EXISTS files_uploader_id_fkey;
ALTER TABLE IF EXISTS messages DROP CONSTRAINT IF EXISTS messages_sender_id_fkey;
ALTER TABLE IF EXISTS message_deliveries DROP CONSTRAINT IF EXISTS message_deliveries_user_id_fkey;
ALTER TABLE IF EXISTS protocol_user_id_mappings DROP CONSTRAINT IF EXISTS protocol_user_id_mappings_user_uuid_fkey;

-- 1) Add new bigint id column for users and backfill from mapping table.
ALTER TABLE users ADD COLUMN IF NOT EXISTS new_id BIGINT;

WITH ranked_mapping AS (
    SELECT DISTINCT ON (m.user_uuid)
        m.user_uuid,
        m.protocol_user_id
    FROM protocol_user_id_mappings m
    ORDER BY m.user_uuid, (m.app_id = 0) DESC, m.updated_at DESC
)
UPDATE users u
SET new_id = rm.protocol_user_id
FROM ranked_mapping rm
WHERE u.id = rm.user_uuid
  AND u.new_id IS NULL;

-- 2) Allocate ids for users without mapping rows.
DO $$
DECLARE
    base_id BIGINT;
BEGIN
    SELECT COALESCE(MAX(val), 0)
    INTO base_id
    FROM (
        SELECT MAX(new_id) AS val FROM users
        UNION ALL
        SELECT MAX(protocol_user_id) AS val FROM protocol_user_id_mappings
    ) t;

    WITH missing AS (
        SELECT id,
               ROW_NUMBER() OVER (ORDER BY created_at, id) AS rn
        FROM users
        WHERE new_id IS NULL
    )
    UPDATE users u
    SET new_id = base_id + missing.rn
    FROM missing
    WHERE u.id = missing.id;
END $$;

ALTER TABLE users ALTER COLUMN new_id SET NOT NULL;

-- 3) Migrate all UUID user FK columns to BIGINT via temp columns.
ALTER TABLE documents ADD COLUMN IF NOT EXISTS creator_id_new BIGINT;
UPDATE documents d
SET creator_id_new = u.new_id
FROM users u
WHERE d.creator_id = u.id;
ALTER TABLE documents ALTER COLUMN creator_id_new SET NOT NULL;

ALTER TABLE files ADD COLUMN IF NOT EXISTS uploader_id_new BIGINT;
UPDATE files f
SET uploader_id_new = u.new_id
FROM users u
WHERE f.uploader_id = u.id;
ALTER TABLE files ALTER COLUMN uploader_id_new SET NOT NULL;

ALTER TABLE messages ADD COLUMN IF NOT EXISTS sender_id_new BIGINT;
UPDATE messages m
SET sender_id_new = u.new_id
FROM users u
WHERE m.sender_id = u.id;
ALTER TABLE messages ALTER COLUMN sender_id_new SET NOT NULL;

ALTER TABLE message_deliveries ADD COLUMN IF NOT EXISTS user_id_new BIGINT;
UPDATE message_deliveries md
SET user_id_new = u.new_id
FROM users u
WHERE md.user_id = u.id;
ALTER TABLE message_deliveries ALTER COLUMN user_id_new SET NOT NULL;

ALTER TABLE audit_logs ADD COLUMN IF NOT EXISTS user_id_new BIGINT;
UPDATE audit_logs al
SET user_id_new = u.new_id
FROM users u
WHERE al.user_id = u.id;
ALTER TABLE audit_logs ALTER COLUMN user_id_new SET NOT NULL;

-- 4) Switch users primary key UUID -> BIGINT.
ALTER TABLE users ALTER COLUMN id DROP DEFAULT;
ALTER TABLE users DROP CONSTRAINT IF EXISTS users_pkey;
ALTER TABLE users ALTER COLUMN id TYPE BIGINT USING new_id;
ALTER TABLE users ADD CONSTRAINT users_pkey PRIMARY KEY (id);
ALTER TABLE users DROP COLUMN new_id;

-- 5) Swap temp FK columns into final names.
ALTER TABLE documents DROP COLUMN creator_id;
ALTER TABLE documents RENAME COLUMN creator_id_new TO creator_id;

ALTER TABLE files DROP COLUMN uploader_id;
ALTER TABLE files RENAME COLUMN uploader_id_new TO uploader_id;

ALTER TABLE messages DROP COLUMN sender_id;
ALTER TABLE messages RENAME COLUMN sender_id_new TO sender_id;

ALTER TABLE message_deliveries DROP COLUMN user_id;
ALTER TABLE message_deliveries RENAME COLUMN user_id_new TO user_id;

ALTER TABLE audit_logs DROP COLUMN user_id;
ALTER TABLE audit_logs RENAME COLUMN user_id_new TO user_id;

-- 6) Rebuild FK constraints to users(id BIGINT).
ALTER TABLE documents
    ADD CONSTRAINT documents_creator_id_fkey
    FOREIGN KEY (creator_id) REFERENCES users(id);

ALTER TABLE files
    ADD CONSTRAINT files_uploader_id_fkey
    FOREIGN KEY (uploader_id) REFERENCES users(id);

ALTER TABLE messages
    ADD CONSTRAINT messages_sender_id_fkey
    FOREIGN KEY (sender_id) REFERENCES users(id);

ALTER TABLE message_deliveries
    ADD CONSTRAINT message_deliveries_user_id_fkey
    FOREIGN KEY (user_id) REFERENCES users(id);

-- 7) Remove legacy mapping table.
DROP TABLE IF EXISTS protocol_user_id_mappings;

COMMIT;
