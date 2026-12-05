-- PostgreSQL rejects this rollback while identity-less Open files are present.
ALTER TABLE public.files
    ALTER COLUMN uploader_id SET NOT NULL,
    ALTER COLUMN md5_hash SET NOT NULL,
    DROP CONSTRAINT ck_files_legacy_identity;

DROP FUNCTION mp_file.reserve_tenant_storage(uuid, bigint);
