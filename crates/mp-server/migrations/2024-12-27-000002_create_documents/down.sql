-- 删除触发器
DROP TRIGGER IF EXISTS documents_updated_at_trigger ON documents;
DROP FUNCTION IF EXISTS update_documents_updated_at();

-- 删除文档表
DROP TABLE IF EXISTS documents;

-- 删除枚举类型
DROP TYPE IF EXISTS document_type;
