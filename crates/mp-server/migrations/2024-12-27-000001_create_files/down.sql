-- 删除触发器
DROP TRIGGER IF EXISTS files_updated_at_trigger ON files;
DROP FUNCTION IF EXISTS update_files_updated_at();

-- 删除文件表
DROP TABLE IF EXISTS files;

-- 删除枚举类型
DROP TYPE IF EXISTS storage_mode;
DROP TYPE IF EXISTS upload_status;
DROP TYPE IF EXISTS file_content_type;
DROP TYPE IF EXISTS attachment_encrypt_type;
