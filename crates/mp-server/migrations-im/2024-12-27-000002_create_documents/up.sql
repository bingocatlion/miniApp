-- 创建文档元数据表
-- 文档ID结构: 文档uuid_用户id的hash_文档创建时间戳
-- 文档与文件是 N:1 的关系，每个文档都是对文件的引用

-- 文档类型枚举 (描述文档内容类型)
CREATE TYPE document_type AS ENUM (
    'image',          -- 图片
    'video',          -- 视频
    'audio',          -- 音频
    'gif',            -- GIF动图
    'pdf',            -- PDF文档
    'word',           -- Word文档
    'excel',          -- Excel表格
    'powerpoint',     -- PPT演示
    'text',           -- 文本文件
    'archive',        -- 压缩包
    'other'           -- 其他
);

-- 文档元数据表
CREATE TABLE documents (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    
    -- 文档ID (按照规范格式: 文档uuid_用户哈希_创建时间戳)
    document_id VARCHAR(200) NOT NULL UNIQUE,
    
    -- 关联的文件ID (外键引用)
    file_id UUID NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    
    -- 文件解密密钥 (加密存储，客户端上传时提供)
    -- 如果文件不需要加密，此字段为空
    decrypt_key VARCHAR(500),
    
    -- 文档类型
    doc_type document_type NOT NULL DEFAULT 'other',
    
    -- 文档创建者
    creator_id UUID NOT NULL, -- f2 task 2.6: no FK here; users.id is already BIGINT when the im set runs (re-added by 2026-04-14-000021_user_id_uuid_to_bigint_im)
    
    -- 元数据 (JSON格式，可存储缩略图URL、尺寸、时长等)
    metadata JSONB,
    
    -- 描述信息
    description TEXT,
    
    -- 时间戳
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    
    -- 软删除
    deleted_at TIMESTAMPTZ
);

-- 索引
CREATE INDEX idx_documents_tenant_id ON documents(tenant_id);
CREATE INDEX idx_documents_document_id ON documents(document_id);
CREATE INDEX idx_documents_file_id ON documents(file_id);
CREATE INDEX idx_documents_creator_id ON documents(creator_id);
CREATE INDEX idx_documents_doc_type ON documents(doc_type);
CREATE INDEX idx_documents_created_at ON documents(created_at);
CREATE INDEX idx_documents_deleted_at ON documents(deleted_at) WHERE deleted_at IS NULL;

-- 更新时间触发器
CREATE OR REPLACE FUNCTION update_documents_updated_at()
RETURNS TRIGGER AS $$
BEGIN
    NEW.updated_at = NOW();
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER documents_updated_at_trigger
    BEFORE UPDATE ON documents
    FOR EACH ROW
    EXECUTE FUNCTION update_documents_updated_at();
