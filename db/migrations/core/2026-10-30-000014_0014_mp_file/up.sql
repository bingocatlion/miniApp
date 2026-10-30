-- 0014_mp_file (db/schema.md §11).
CREATE SCHEMA mp_file;
-- open.store.sync
CREATE TABLE mp_file.store_kv (tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL, user_id uuid NOT NULL, key text NOT NULL, value jsonb NOT NULL,
  version bigint NOT NULL, deleted boolean NOT NULL DEFAULT false, updated_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (tenant_id, miniapp_id, user_id, key));
CREATE TABLE mp_file.file_quota_usage (tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL, used_bytes bigint NOT NULL DEFAULT 0, file_count bigint NOT NULL DEFAULT 0,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (tenant_id, miniapp_id));
CREATE TABLE mp_file.upload_session (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL, user_id uuid, file_id uuid,
  purpose text NOT NULL DEFAULT 'user_file' CHECK (purpose IN ('user_file','package','sticker','export')), meta jsonb NOT NULL DEFAULT '{}',
  storage_upload_id text, part_size int NOT NULL, total_size bigint NOT NULL, parts_done int[] NOT NULL DEFAULT '{}', sha256 mp_platform.sha256, expires_at timestamptz NOT NULL,
  state text NOT NULL DEFAULT 'open' CHECK (state IN ('open','completed','aborted','expired')),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
SELECT mp_platform.install_touch_triggers('mp_file');
