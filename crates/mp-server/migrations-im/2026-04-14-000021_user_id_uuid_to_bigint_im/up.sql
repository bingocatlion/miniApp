-- f2 task 2.6 split (backend-copy-plan.md §5, ADR-0002): IM part of 2026-04-14-000021_user_id_uuid_to_bigint. The core
-- part already switched users.id to BIGINT, so the UUID creator_id of documents (created by the im set without a
-- foreign key to users, see 2024-12-27-000002_create_documents) can no longer be mapped through users; rows are
-- mapped through protocol_user_id_mappings where present and the column is rebuilt as BIGINT.

BEGIN;

ALTER TABLE IF EXISTS documents DROP CONSTRAINT IF EXISTS documents_creator_id_fkey;

ALTER TABLE documents ADD COLUMN IF NOT EXISTS creator_id_new BIGINT;
UPDATE documents d
SET creator_id_new = m.protocol_user_id
FROM (
    SELECT DISTINCT ON (user_uuid) user_uuid, protocol_user_id
    FROM protocol_user_id_mappings
    ORDER BY user_uuid, (app_id = 0) DESC, updated_at DESC
) m
WHERE d.creator_id = m.user_uuid;
ALTER TABLE documents ALTER COLUMN creator_id_new SET NOT NULL;

ALTER TABLE documents DROP COLUMN creator_id;
ALTER TABLE documents RENAME COLUMN creator_id_new TO creator_id;

ALTER TABLE documents
    ADD CONSTRAINT documents_creator_id_fkey
    FOREIGN KEY (creator_id) REFERENCES users(id);

-- Remove legacy mapping table.
DROP TABLE IF EXISTS protocol_user_id_mappings;

COMMIT;
