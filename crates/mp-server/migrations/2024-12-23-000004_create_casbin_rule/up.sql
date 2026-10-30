-- 创建 Casbin 规则表 (用于 diesel-adapter)
CREATE TABLE casbin_rule (
    id SERIAL PRIMARY KEY,
    ptype VARCHAR(12) NOT NULL,
    v0 VARCHAR(128) NOT NULL DEFAULT '',
    v1 VARCHAR(128) NOT NULL DEFAULT '',
    v2 VARCHAR(128) NOT NULL DEFAULT '',
    v3 VARCHAR(128) NOT NULL DEFAULT '',
    v4 VARCHAR(128) NOT NULL DEFAULT '',
    v5 VARCHAR(128) NOT NULL DEFAULT ''
);

-- 创建索引
CREATE INDEX idx_casbin_rule_ptype ON casbin_rule(ptype);
CREATE INDEX idx_casbin_rule_v0 ON casbin_rule(v0);
CREATE INDEX idx_casbin_rule_v1 ON casbin_rule(v1);

-- 插入默认策略 (RBAC with Domains)
-- 策略格式: p, sub, dom, obj, act
-- 角色继承格式: g, user, role, domain

-- 超级管理员角色策略 (默认租户)
INSERT INTO casbin_rule (ptype, v0, v1, v2, v3) VALUES
    ('p', 'admin', 'default', '*', '*'),
    ('p', 'admin', 'default', '/dashboard/*', 'read'),
    ('p', 'admin', 'default', '/system/*', 'read'),
    ('p', 'admin', 'default', '/system/*', 'write');

-- 普通用户角色策略
INSERT INTO casbin_rule (ptype, v0, v1, v2, v3) VALUES
    ('p', 'user', 'default', '/dashboard/*', 'read');

-- 用户-角色关联 (g, user_id, role, domain)
INSERT INTO casbin_rule (ptype, v0, v1, v2) VALUES
    ('g', '00000000-0000-0000-0000-000000000001', 'admin', 'default');
