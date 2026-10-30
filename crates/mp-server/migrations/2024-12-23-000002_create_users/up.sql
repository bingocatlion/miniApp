-- 创建用户表 (迁移自 gf-vben user表)
CREATE TABLE users (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id UUID NOT NULL REFERENCES tenants(id) ON DELETE CASCADE,
    username VARCHAR(50) NOT NULL,
    email VARCHAR(100) NOT NULL,
    password_hash VARCHAR(255) NOT NULL,
    real_name VARCHAR(100),
    avatar VARCHAR(500),
    phone VARCHAR(20),
    is_active BOOLEAN DEFAULT TRUE NOT NULL,
    created_at TIMESTAMPTZ DEFAULT NOW() NOT NULL,
    updated_at TIMESTAMPTZ DEFAULT NOW() NOT NULL,
    deleted_at TIMESTAMPTZ,
    CONSTRAINT unique_tenant_username UNIQUE(tenant_id, username),
    CONSTRAINT unique_tenant_email UNIQUE(tenant_id, email)
);

-- 创建索引
CREATE INDEX idx_users_tenant_id ON users(tenant_id);
CREATE INDEX idx_users_username ON users(username);
CREATE INDEX idx_users_email ON users(email);
CREATE INDEX idx_users_is_active ON users(is_active);
CREATE INDEX idx_users_deleted_at ON users(deleted_at) WHERE deleted_at IS NULL;

-- 插入默认管理员用户 (密码: admin123, 使用 argon2 哈希)
-- 注意: 生产环境应使用真实的 argon2 哈希值
INSERT INTO users (id, tenant_id, username, email, password_hash, real_name, is_active)
VALUES (
    '00000000-0000-0000-0000-000000000001',
    '00000000-0000-0000-0000-000000000001',
    'admin',
    'admin@example.com',
    '$argon2id$v=19$m=19456,t=2,p=1$fKZeNouyw2pWDIxeJ4S0Ow$YKR16ZC/dkeOHkWjGNEvdKwiadJISW6giJ857V2Kz0E',
    '超级管理员',
    TRUE
);
