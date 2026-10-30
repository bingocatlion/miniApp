-- Seed system management menus (global tenant: NULL)
INSERT INTO routers (
    tenant_id,
    parent_id,
    path,
    name,
    component,
    redirect,
    title,
    icon,
    order_no,
    status
)
SELECT
    NULL,
    0,
    '/system',
    'System',
    'BasicLayout',
    '/system/permissions',
    '系统管理',
    'lucide:settings',
    2,
    1
WHERE NOT EXISTS (
    SELECT 1
    FROM routers
    WHERE tenant_id IS NULL
      AND parent_id = 0
      AND path = '/system'
      AND deleted_at IS NULL
);

INSERT INTO routers (
    tenant_id,
    parent_id,
    path,
    name,
    component,
    title,
    icon,
    order_no,
    status
)
SELECT
    NULL,
    parent.id,
    'permissions',
    'SystemPermissions',
    '/admin/permissions/index',
    '权限管理',
    'lucide:shield-check',
    1,
    1
FROM (
    SELECT id
    FROM routers
    WHERE tenant_id IS NULL
      AND parent_id = 0
      AND path = '/system'
      AND deleted_at IS NULL
    ORDER BY id
    LIMIT 1
) AS parent
WHERE NOT EXISTS (
    SELECT 1
    FROM routers
    WHERE tenant_id IS NULL
      AND name = 'SystemPermissions'
      AND deleted_at IS NULL
);

INSERT INTO routers (
    tenant_id,
    parent_id,
    path,
    name,
    component,
    title,
    icon,
    order_no,
    status
)
SELECT
    NULL,
    parent.id,
    'menus',
    'SystemMenus',
    '/system/menus/index',
    '菜单管理',
    'lucide:menu-square',
    2,
    1
FROM (
    SELECT id
    FROM routers
    WHERE tenant_id IS NULL
      AND parent_id = 0
      AND path = '/system'
      AND deleted_at IS NULL
    ORDER BY id
    LIMIT 1
) AS parent
WHERE NOT EXISTS (
    SELECT 1
    FROM routers
    WHERE tenant_id IS NULL
      AND name = 'SystemMenus'
      AND deleted_at IS NULL
);

INSERT INTO routers (
    tenant_id,
    parent_id,
    path,
    name,
    component,
    title,
    icon,
    order_no,
    status
)
SELECT
    NULL,
    parent.id,
    'admins',
    'SystemAdmins',
    '/system/admins/index',
    '管理员管理',
    'lucide:user-cog',
    3,
    1
FROM (
    SELECT id
    FROM routers
    WHERE tenant_id IS NULL
      AND parent_id = 0
      AND path = '/system'
      AND deleted_at IS NULL
    ORDER BY id
    LIMIT 1
) AS parent
WHERE NOT EXISTS (
    SELECT 1
    FROM routers
    WHERE tenant_id IS NULL
      AND name = 'SystemAdmins'
      AND deleted_at IS NULL
);

-- Seed Casbin policies for admin role in default domain
INSERT INTO casbin_rule (ptype, v0, v1, v2, v3)
SELECT 'p', 'admin', 'default', '/api/v1/menu/**', 'manage'
WHERE NOT EXISTS (
    SELECT 1
    FROM casbin_rule
    WHERE ptype = 'p'
      AND v0 = 'admin'
      AND v1 = 'default'
      AND v2 = '/api/v1/menu/**'
      AND v3 = 'manage'
);

INSERT INTO casbin_rule (ptype, v0, v1, v2, v3)
SELECT 'p', 'admin', 'default', '/api/v1/permissions/**', 'manage'
WHERE NOT EXISTS (
    SELECT 1
    FROM casbin_rule
    WHERE ptype = 'p'
      AND v0 = 'admin'
      AND v1 = 'default'
      AND v2 = '/api/v1/permissions/**'
      AND v3 = 'manage'
);
