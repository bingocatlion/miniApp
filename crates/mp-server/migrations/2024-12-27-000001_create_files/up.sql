-- 创建文件表
-- 文件ID结构: 时间戳_用户ID的hashid_附件类型(uint8)_文件类型(uint8)_文件uuid

-- 附件类型枚举 (用于描述加密方式)
CREATE TYPE attachment_encrypt_type AS ENUM (
    'none',           -- 0: 不加密
    'aes_cbc',        -- 1: AES-CBC加密
    'aes_gcm',        -- 2: AES-GCM加密
    'chacha20'        -- 3: ChaCha20加密
);

-- 文件类型枚举
CREATE TYPE file_content_type AS ENUM (
    'unknown',        -- 0: 未知类型
    'image',          -- 1: 图片
    'video',          -- 2: 视频
    'audio',          -- 3: 音频
    'document',       -- 4: 文档 (PDF, DOC等)
    'archive',        -- 5: 压缩包
    'text',           -- 6: 文本文件
    'gif',            -- 7: GIF动图
    'other'           -- 8: 其他
);

-- 上传状态枚举
CREATE TYPE upload_status AS ENUM (
    'pending',        -- 待上传
    'uploading',      -- 上传中
    'completed',      -- 已完成
    'failed'          -- 上传失败
);

-- 存储模式枚举
CREATE TYPE storage_mode AS ENUM (
    'local',          -- 本地存储
    'proxy_s3',       -- 代理S3存储
    'direct_s3'       -- 直接S3存储
);

-- 文件表
CREATE TABLE files (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    uploader_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    
    -- 文件ID (按照规范格式: 时间戳_用户哈希_附件类型_文件类型_uuid)
    file_id VARCHAR(200) NOT NULL UNIQUE,
    
    -- 文件基本信息
    original_name VARCHAR(255) NOT NULL,
    file_size BIGINT NOT NULL,
    md5_hash VARCHAR(32) NOT NULL,
    mime_type VARCHAR(100),
    
    -- 类型信息
    encrypt_type attachment_encrypt_type NOT NULL DEFAULT 'none',
    content_type file_content_type NOT NULL DEFAULT 'unknown',
    
    -- 存储信息
    storage_mode storage_mode NOT NULL DEFAULT 'local',
    bucket VARCHAR(100) NOT NULL,
    storage_path VARCHAR(500) NOT NULL,

    -- 分片上传信息
    is_multipart BOOLEAN DEFAULT FALSE,
    multipart_upload_id VARCHAR(200),
    total_parts INTEGER,
    uploaded_parts INTEGER DEFAULT 0,
    upload_status upload_status NOT NULL DEFAULT 'pending',
    
    -- 时间戳
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    completed_at TIMESTAMPTZ,
    
    -- 软删除
    deleted_at TIMESTAMPTZ
);

-- 索引
CREATE INDEX idx_files_tenant_id ON files(tenant_id);
CREATE INDEX idx_files_uploader_id ON files(uploader_id);
CREATE INDEX idx_files_file_id ON files(file_id);
CREATE INDEX idx_files_md5_hash ON files(md5_hash);
CREATE INDEX idx_files_bucket ON files(bucket);
CREATE INDEX idx_files_bucket_md5 ON files(bucket, md5_hash);
CREATE INDEX idx_files_upload_status ON files(upload_status);
CREATE INDEX idx_files_created_at ON files(created_at);
CREATE INDEX idx_files_deleted_at ON files(deleted_at) WHERE deleted_at IS NULL;

-- 更新时间触发器
CREATE OR REPLACE FUNCTION update_files_updated_at()
RETURNS TRIGGER AS $$
BEGIN
    NEW.updated_at = NOW();
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER files_updated_at_trigger
    BEFORE UPDATE ON files
    FOR EACH ROW
    EXECUTE FUNCTION update_files_updated_at();
