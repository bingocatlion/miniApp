-- Remove seeded system management menus
DELETE FROM routers
WHERE tenant_id IS NULL
  AND name IN ('SystemPermissions', 'SystemMenus', 'SystemAdmins')
  AND deleted_at IS NULL;

DELETE FROM routers
WHERE tenant_id IS NULL
  AND name = 'System'
  AND path = '/system'
  AND deleted_at IS NULL;

-- Remove seeded Casbin policies
DELETE FROM casbin_rule
WHERE ptype = 'p'
  AND v0 = 'admin'
  AND v1 = 'default'
  AND (
    (v2 = '/api/v1/menu/**' AND v3 = 'manage')
    OR (v2 = '/api/v1/permissions/**' AND v3 = 'manage')
  );
