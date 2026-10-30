-- Normalize dialogs table to Diesel schema expected by backend/src/schema.rs.
-- This migration is idempotent and handles legacy dialog tables created with
-- legacy columns/types.

DO $$
DECLARE
    has_dialogs BOOLEAN;
    needs_rebuild BOOLEAN;
BEGIN
    SELECT to_regclass('public.dialogs') IS NOT NULL INTO has_dialogs;

    IF has_dialogs THEN
        SELECT
            EXISTS (
                SELECT 1
                FROM information_schema.columns
                WHERE table_schema = 'public'
                  AND table_name = 'dialogs'
                  AND column_name = 'peer_type'
                  AND data_type <> 'character varying'
            )
            OR EXISTS (
                SELECT 1
                FROM information_schema.columns
                WHERE table_schema = 'public'
                  AND table_name = 'dialogs'
                  AND column_name = 'notify_settings'
                  AND data_type <> 'jsonb'
            )
            OR EXISTS (
                SELECT 1
                FROM information_schema.columns
                WHERE table_schema = 'public'
                  AND table_name = 'dialogs'
                  AND column_name = 'updated_at'
                  AND data_type <> 'timestamp with time zone'
            )
            OR NOT EXISTS (
                SELECT 1
                FROM information_schema.columns
                WHERE table_schema = 'public'
                  AND table_name = 'dialogs'
                  AND column_name = 'notify_settings_from'
            )
            OR NOT EXISTS (
                SELECT 1
                FROM information_schema.columns
                WHERE table_schema = 'public'
                  AND table_name = 'dialogs'
                  AND column_name = 'created_at'
            )
            OR NOT EXISTS (
                SELECT 1
                FROM information_schema.columns
                WHERE table_schema = 'public'
                  AND table_name = 'dialogs'
                  AND column_name = 'deleted_at'
            )
        INTO needs_rebuild;
    ELSE
        needs_rebuild := TRUE;
    END IF;

    IF needs_rebuild THEN
        IF has_dialogs THEN
            IF to_regclass('public.dialogs_legacy_20260419') IS NULL THEN
                ALTER TABLE dialogs RENAME TO dialogs_legacy_20260419;
            ELSE
                DROP TABLE dialogs;
            END IF;
        END IF;

        CREATE TABLE IF NOT EXISTS dialogs (
            app_id BIGINT NOT NULL,
            peer_type VARCHAR(20) NOT NULL,
            peer_id BIGINT NOT NULL,
            top_message BIGINT NOT NULL DEFAULT 0,
            read_inbox_max BIGINT NOT NULL DEFAULT 0,
            unread_count INT NOT NULL DEFAULT 0,
            pts BIGINT NOT NULL DEFAULT 0,
            folder_id INT NOT NULL DEFAULT 0,
            pinned_order INT,
            notify_settings JSONB,
            notify_settings_from BIGINT,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            deleted_at TIMESTAMPTZ,
            PRIMARY KEY (app_id, peer_type, peer_id)
        );
    ELSE
        ALTER TABLE dialogs
            ADD COLUMN IF NOT EXISTS notify_settings_from BIGINT;
        ALTER TABLE dialogs
            ADD COLUMN IF NOT EXISTS created_at TIMESTAMPTZ NOT NULL DEFAULT NOW();
        ALTER TABLE dialogs
            ADD COLUMN IF NOT EXISTS deleted_at TIMESTAMPTZ;
    END IF;
END
$$;

CREATE INDEX IF NOT EXISTS idx_dialogs_folder_pinned
ON dialogs(app_id, folder_id, pinned_order)
WHERE pinned_order IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_dialogs_updated_at
ON dialogs(app_id, updated_at DESC)
WHERE deleted_at IS NULL;
