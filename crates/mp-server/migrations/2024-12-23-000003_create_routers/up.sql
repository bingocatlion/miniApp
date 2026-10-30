-- 创建菜单/路由表 (迁移自 gf-vben router表)
CREATE TABLE routers (
    id SERIAL PRIMARY KEY,
    tenant_id UUID REFERENCES tenants(id) ON DELETE CASCADE,
    parent_id INTEGER DEFAULT 0 NOT NULL,
    path VARCHAR(255) NOT NULL,
    name VARCHAR(255) NOT NULL,
    component VARCHAR(255),
    redirect VARCHAR(255),
    title VARCHAR(255) NOT NULL,
    icon VARCHAR(50),
    order_no INTEGER DEFAULT 0 NOT NULL,
    status INTEGER DEFAULT 1 NOT NULL,
    hide_menu BOOLEAN DEFAULT FALSE NOT NULL,
    hide_breadcrumb BOOLEAN DEFAULT FALSE NOT NULL,
    hide_children_in_menu BOOLEAN DEFAULT FALSE NOT NULL,
    affix BOOLEAN DEFAULT FALSE NOT NULL,
    frame_src VARCHAR(500),
    permission_code VARCHAR(100),
    created_at TIMESTAMPTZ DEFAULT NOW() NOT NULL,
    updated_at TIMESTAMPTZ DEFAULT NOW() NOT NULL,
    deleted_at TIMESTAMPTZ
);

-- 创建索引
CREATE INDEX idx_routers_tenant_id ON routers(tenant_id);
CREATE INDEX idx_routers_parent_id ON routers(parent_id);
CREATE INDEX idx_routers_status ON routers(status);
CREATE INDEX idx_routers_order_no ON routers(order_no);
CREATE INDEX idx_routers_deleted_at ON routers(deleted_at) WHERE deleted_at IS NULL;

-- 插入默认菜单 (租户为NULL表示系统级菜单)
INSERT INTO routers (tenant_id, parent_id, path, name, component, redirect, title, icon, order_no, status)
VALUES 
    -- Dashboard
    (NULL, 0, '/dashboard', 'Dashboard', 'LAYOUT', '/dashboard/analysis', '仪表盘', 'ion:grid-outline', 1, 1),
    (NULL, 1, 'analysis', 'Analysis', '/dashboard/analysis/index', NULL, '分析页', 'ion:stats-chart', 1, 1),
    (NULL, 1, 'workbench', 'Workbench', '/dashboard/workbench/index', NULL, '工作台', 'ion:desktop-outline', 2, 1),
    
    -- System Management
    (NULL, 0, '/system', 'System', 'LAYOUT', '/system/account', '系统管理', 'ion:settings-outline', 99, 1),
    (NULL, 4, 'account', 'AccountManagement', '/demo/system/account/index', NULL, '账号管理', 'ion:person-outline', 1, 1),
    (NULL, 4, 'role', 'RoleManagement', '/demo/system/role/index', NULL, '角色管理', 'ion:people-outline', 2, 1),
    (NULL, 4, 'menu', 'MenuManagement', '/demo/system/menu/index', NULL, '菜单管理', 'ion:menu-outline', 3, 1);
