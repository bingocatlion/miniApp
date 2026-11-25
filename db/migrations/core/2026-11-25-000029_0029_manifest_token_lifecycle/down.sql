DROP FUNCTION mp_dist.lookup_manifest_token(bytea, timestamptz);
DROP FUNCTION mp_dist.rotate_manifest_token(uuid, uuid, uuid, bytea, timestamptz);
ALTER TABLE mp_dist.manifest_token DROP COLUMN issue_order;
