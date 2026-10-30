-- 0001 沿用 backend 基础表 (db/schema.md §0, §1; ADR-0002 §3). Column sets are the upstream final shape
-- (crates/backend/migrations 2024-12-23-*, 2024-12-27-000001, later alterations, 2026-05-05-000025,
-- 2026-07-14-000026) plus the §1 additions. Upstream `audit_logs` is not created (ADR-0002); `documents` and
-- `admin_logs` belong to the im set (ADR-0002). The casbin domain rewrite is 0001b (f3).
CREATE TABLE public.tenants (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    name varchar(100) NOT NULL,
    domain varchar(100) NOT NULL UNIQUE,
    config jsonb DEFAULT '{}'::jsonb,
    status varchar(20) DEFAULT 'active',
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    -- §1
    state text NOT NULL DEFAULT 'active' CHECK (state IN ('pending','active','suspended','tombstoned')),
    tenant_key_enc bytea,
    plan_id uuid,
    default_locale text NOT NULL DEFAULT 'zh-CN',
    locales text[] NOT NULL DEFAULT '{zh-CN}',
    revision bigint NOT NULL DEFAULT 1,
    tenant_ref text UNIQUE);
CREATE INDEX idx_tenants_domain ON public.tenants (domain);
CREATE INDEX idx_tenants_status ON public.tenants (status);

CREATE TABLE public.users (
    id bigint PRIMARY KEY,
    tenant_id uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    username varchar(50) NOT NULL,
    email varchar(100) NOT NULL,
    password_hash varchar(255) NOT NULL,
    real_name varchar(100),
    avatar varchar(500),
    phone varchar(20),
    is_active boolean NOT NULL DEFAULT true,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    deleted_at timestamptz,
    -- §1
    public_id uuid NOT NULL DEFAULT mp_platform.uuid_v7() UNIQUE,
    locale text,
    mfa_enabled boolean NOT NULL DEFAULT false,
    mfa_recovery_hashes text[] NOT NULL DEFAULT '{}',
    mfa_secret_enc bytea,
    account_kind text NOT NULL DEFAULT 'developer' CHECK (account_kind IN ('developer','tenant_staff','operator')),
    CONSTRAINT unique_tenant_email UNIQUE (tenant_id, email),
    CONSTRAINT unique_tenant_username UNIQUE (tenant_id, username));
CREATE INDEX idx_users_deleted_at ON public.users (deleted_at) WHERE deleted_at IS NULL;
CREATE INDEX idx_users_email ON public.users (email);
CREATE INDEX idx_users_is_active ON public.users (is_active);
CREATE INDEX idx_users_tenant_id ON public.users (tenant_id);
CREATE INDEX idx_users_username ON public.users (username);

CREATE TABLE public.routers (
    id serial PRIMARY KEY,
    tenant_id uuid REFERENCES public.tenants(id) ON DELETE CASCADE,
    parent_id integer NOT NULL DEFAULT 0,
    path varchar(255) NOT NULL,
    name varchar(255) NOT NULL,
    component varchar(255),
    redirect varchar(255),
    title varchar(255) NOT NULL,
    icon varchar(50),
    order_no integer NOT NULL DEFAULT 0,
    status integer NOT NULL DEFAULT 1,
    hide_menu boolean NOT NULL DEFAULT false,
    hide_breadcrumb boolean NOT NULL DEFAULT false,
    hide_children_in_menu boolean NOT NULL DEFAULT false,
    affix boolean NOT NULL DEFAULT false,
    frame_src varchar(500),
    permission_code varchar(100),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    deleted_at timestamptz,
    -- §1
    surface text NOT NULL DEFAULT 'admin' CHECK (surface IN ('dev','tenant','admin')));
CREATE INDEX idx_routers_deleted_at ON public.routers (deleted_at) WHERE deleted_at IS NULL;
CREATE INDEX idx_routers_order_no ON public.routers (order_no);
CREATE INDEX idx_routers_parent_id ON public.routers (parent_id);
CREATE INDEX idx_routers_status ON public.routers (status);
CREATE INDEX idx_routers_tenant_id ON public.routers (tenant_id);

CREATE TABLE public.casbin_rule (
    id serial PRIMARY KEY,
    ptype varchar(12) NOT NULL,
    v0 varchar(128) NOT NULL DEFAULT '',
    v1 varchar(128) NOT NULL DEFAULT '',
    v2 varchar(128) NOT NULL DEFAULT '',
    v3 varchar(128) NOT NULL DEFAULT '',
    v4 varchar(128) NOT NULL DEFAULT '',
    v5 varchar(128) NOT NULL DEFAULT '',
    app_id bigint NOT NULL DEFAULT 0);
CREATE INDEX idx_casbin_rule_app_id ON public.casbin_rule (app_id);
CREATE INDEX idx_casbin_rule_ptype ON public.casbin_rule (ptype);
CREATE INDEX idx_casbin_rule_v0 ON public.casbin_rule (v0);
CREATE INDEX idx_casbin_rule_v1 ON public.casbin_rule (v1);

CREATE TYPE public.attachment_encrypt_type AS ENUM ('none', 'aes_cbc', 'aes_gcm', 'chacha20');
CREATE TYPE public.file_content_type AS ENUM ('unknown', 'image', 'video', 'audio', 'document', 'archive', 'text', 'gif', 'other');
CREATE TYPE public.upload_status AS ENUM ('pending', 'uploading', 'completed', 'failed');
CREATE TYPE public.storage_mode AS ENUM ('local', 'proxy_s3', 'direct_s3');

-- files: upstream final columns; tenant_id kept NOT NULL (upstream 2026-04-10-000015 dropped it, but §1/§13 index
-- it and RLS class A needs it); the upstream bigint IM app_id is replaced by the §1 `app_id uuid` (mini program).
CREATE TABLE public.files (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id uuid NOT NULL REFERENCES public.tenants(id) ON DELETE CASCADE,
    file_id varchar(200) NOT NULL UNIQUE,
    original_name varchar(255) NOT NULL,
    file_size bigint NOT NULL,
    md5_hash varchar(32) NOT NULL,
    mime_type varchar(100),
    encrypt_type public.attachment_encrypt_type NOT NULL DEFAULT 'none',
    content_type public.file_content_type NOT NULL DEFAULT 'unknown',
    storage_mode public.storage_mode NOT NULL DEFAULT 'local',
    bucket varchar(100) NOT NULL,
    storage_path varchar(500) NOT NULL,
    is_multipart boolean DEFAULT false,
    multipart_upload_id varchar(200),
    total_parts integer,
    uploaded_parts integer DEFAULT 0,
    upload_status public.upload_status NOT NULL DEFAULT 'pending',
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    completed_at timestamptz,
    deleted_at timestamptz,
    encryption_key text,
    uploader_id bigint NOT NULL REFERENCES public.users(id),
    media_role varchar(32),
    relation_flags integer,
    variant_type varchar(64),
    variant_param_hash bigint,
    source_uuid varchar(64),
    source_file_id varchar(256),
    cover_file_id varchar(256),
    cover_params_json text,
    media_metadata_json text,
    processing_status varchar(32),
    processing_error_json text,
    -- §1
    app_id uuid,
    owner_user_id uuid,
    scope text NOT NULL DEFAULT 'platform' CHECK (scope IN ('platform','package','miniapp_user','sticker','export')));
CREATE INDEX idx_files_app_cover_file_id ON public.files (app_id, cover_file_id);
CREATE INDEX idx_files_app_id ON public.files (app_id);
CREATE INDEX idx_files_app_id_md5 ON public.files (app_id, md5_hash) WHERE deleted_at IS NULL;
CREATE INDEX idx_files_app_media_role ON public.files (app_id, media_role);
CREATE INDEX idx_files_app_source_file_id ON public.files (app_id, source_file_id);
CREATE INDEX idx_files_app_source_uuid ON public.files (app_id, source_uuid);
CREATE INDEX idx_files_bucket ON public.files (bucket);
CREATE INDEX idx_files_bucket_md5 ON public.files (bucket, md5_hash);
CREATE INDEX idx_files_created_at ON public.files (created_at);
CREATE INDEX idx_files_deleted_at ON public.files (deleted_at) WHERE deleted_at IS NULL;
CREATE INDEX idx_files_file_id ON public.files (file_id);
CREATE INDEX idx_files_md5_hash ON public.files (md5_hash);
CREATE INDEX idx_files_upload_status ON public.files (upload_status);
CREATE INDEX ix_files_app_owner ON public.files (tenant_id, app_id, owner_user_id);

CREATE TABLE public.auth_refresh_sessions (
    token_hash varchar(128) PRIMARY KEY,
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    user_id bigint NOT NULL,
    device_id bigint NOT NULL,
    protocol_session_id bigint NOT NULL,
    auth_session_id uuid NOT NULL,
    token_prefix varchar(32) NOT NULL,
    client_ip varchar(128),
    user_agent text,
    platform_id varchar(128),
    created_at timestamptz NOT NULL DEFAULT now(),
    last_seen_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL,
    revoked_at timestamptz);
CREATE INDEX idx_auth_refresh_sessions_active ON public.auth_refresh_sessions (expires_at, revoked_at);
CREATE UNIQUE INDEX idx_auth_refresh_sessions_app_auth ON public.auth_refresh_sessions (app_id, auth_session_id);
CREATE INDEX idx_auth_refresh_sessions_last_seen ON public.auth_refresh_sessions (last_seen_at DESC);
CREATE INDEX idx_auth_refresh_sessions_scope ON public.auth_refresh_sessions (tenant_id, app_id, user_id, device_id, protocol_session_id, auth_session_id);
CREATE INDEX idx_auth_refresh_sessions_tenant_user ON public.auth_refresh_sessions (tenant_id, user_id);

CREATE TABLE public.auth_session_outbox (
    event_id uuid PRIMARY KEY,
    tenant_id uuid NOT NULL,
    app_id bigint NOT NULL,
    user_id bigint NOT NULL,
    device_id bigint NOT NULL,
    protocol_session_id bigint NOT NULL,
    auth_session_id uuid NOT NULL,
    event_kind varchar(64) NOT NULL,
    payload_reason text NOT NULL CONSTRAINT auth_session_outbox_payload_reason_check
      CHECK (position('method_id' IN lower(payload_reason)) = 0 AND position('apimethodid' IN lower(payload_reason)) = 0),
    status varchar(32) NOT NULL,
    retry_count integer NOT NULL DEFAULT 0,
    next_attempt_at_ms bigint NOT NULL,
    lease_owner varchar(255),
    lease_token uuid,
    lease_expires_at_ms bigint,
    last_error text CONSTRAINT auth_session_outbox_last_error_check CHECK (length(last_error) <= 1024),
    created_at_ms bigint NOT NULL,
    delivered_at_ms bigint,
    CONSTRAINT uq_auth_session_outbox_event_kind UNIQUE (app_id, auth_session_id, event_kind));
CREATE INDEX idx_auth_session_outbox_app_auth ON public.auth_session_outbox (app_id, auth_session_id);
CREATE INDEX idx_auth_session_outbox_due ON public.auth_session_outbox (status, next_attempt_at_ms, lease_expires_at_ms);

SELECT mp_platform.install_touch_triggers('public');
