//! Casbin 权限系统集成测试
//!
//! 测试策略 CRUD、权限验证、角色继承、多租户隔离等场景

#![cfg(feature = "enable-casbin-tests")]

use std::env;

#[cfg(feature = "diesel-backend")]
use mp_server::db;
#[cfg(feature = "diesel-backend")]
use mp_server::repository::diesel_impl::DieselCasbinRepository;
use mp_server::repository::{CasbinFilter, CasbinRepository, CasbinRule};

/// 测试环境初始化
fn init_test_env() {
    dotenvy::dotenv().ok();
    env_logger::try_init().ok();
}

// ============================================================================
// CasbinRule 单元测试
// ============================================================================

#[test]
fn test_casbin_rule_new_policy() {
    let rule = CasbinRule::new_policy("admin", "default", "/api/v1/users/*", "read");

    assert_eq!(rule.ptype, "p");
    assert_eq!(rule.v0, "admin");
    assert_eq!(rule.v1, "default");
    assert_eq!(rule.v2, "/api/v1/users/*");
    assert_eq!(rule.v3, "read");
    assert!(rule.v4.is_empty());
    assert!(rule.v5.is_empty());
}

#[test]
fn test_casbin_rule_new_role_assignment() {
    let user_id = "user-123";
    let rule = CasbinRule::new_role_assignment(user_id, "admin", "tenant-1");

    assert_eq!(rule.ptype, "g");
    assert_eq!(rule.v0, user_id);
    assert_eq!(rule.v1, "admin");
    assert_eq!(rule.v2, "tenant-1");
}

#[test]
fn test_casbin_rule_new_role_inheritance() {
    let rule = CasbinRule::new_role_inheritance("admin", "user", "default");

    assert_eq!(rule.ptype, "g2");
    assert_eq!(rule.v0, "admin");
    assert_eq!(rule.v1, "user");
    assert_eq!(rule.v2, "default");
}

#[test]
fn test_casbin_rule_to_vec() {
    let rule = CasbinRule::new_policy("admin", "default", "/api/**", "*");
    let vec = rule.to_vec();

    assert_eq!(vec, vec!["admin", "default", "/api/**", "*"]);
}

// ============================================================================
// Casbin Enforcer 测试 (使用内存模型)
// ============================================================================

#[cfg(test)]
mod enforcer_tests {
    use casbin::{CoreApi, DefaultModel, Enforcer, MemoryAdapter, MgmtApi, RbacApi};

    const MODEL_CONF: &str = r#"
[request_definition]
r = sub, dom, obj, act

[policy_definition]
p = sub, dom, obj, act

[role_definition]
g = _, _, _
g2 = _, _, _

[policy_effect]
e = some(where (p.eft == allow))

[matchers]
m = (g(r.sub, p.sub, r.dom) || g2(r.sub, p.sub, r.dom)) && \
    (r.dom == p.dom || p.dom == "*") && \
    keyMatch2(r.obj, p.obj) && \
    (r.act == p.act || p.act == "*" || (p.act == "manage" && (r.act == "read" || r.act == "write" || r.act == "delete" || r.act == "manage")))
"#;

    async fn create_enforcer() -> Enforcer {
        let model = DefaultModel::from_str(MODEL_CONF).await.unwrap();
        let adapter = MemoryAdapter::default();
        Enforcer::new(model, adapter).await.unwrap()
    }

    #[tokio::test]
    async fn test_basic_permission_check() {
        let mut enforcer = create_enforcer().await;

        // 添加策略: admin 角色在 default 域有 /api/v1/users/* 的 read 权限
        enforcer
            .add_policy(vec![
                "admin".to_string(),
                "default".to_string(),
                "/api/v1/users/*".to_string(),
                "read".to_string(),
            ])
            .await
            .unwrap();

        // 为用户分配角色
        enforcer
            .add_role_for_user("user-123", "admin", Some("default"))
            .await
            .unwrap();

        // 测试权限检查
        let allowed = enforcer
            .enforce(("user-123", "default", "/api/v1/users/456", "read"))
            .unwrap();
        assert!(allowed, "User should have read access to /api/v1/users/456");

        // 测试无权限场景
        let denied = enforcer
            .enforce(("user-123", "default", "/api/v1/users/456", "delete"))
            .unwrap();
        assert!(!denied, "User should not have delete access");
    }

    #[tokio::test]
    async fn test_wildcard_action() {
        let mut enforcer = create_enforcer().await;

        // 添加策略: admin 可以执行任何操作
        enforcer
            .add_policy(vec![
                "admin".to_string(),
                "default".to_string(),
                "/api/v1/**".to_string(),
                "*".to_string(),
            ])
            .await
            .unwrap();

        enforcer
            .add_role_for_user("super-user", "admin", Some("default"))
            .await
            .unwrap();

        // 测试各种操作
        assert!(enforcer
            .enforce(("super-user", "default", "/api/v1/users", "read"))
            .unwrap());
        assert!(enforcer
            .enforce(("super-user", "default", "/api/v1/users", "write"))
            .unwrap());
        assert!(enforcer
            .enforce((
                "super-user",
                "default",
                "/api/v1/users/123/profile",
                "delete"
            ))
            .unwrap());
    }

    #[tokio::test]
    async fn test_manage_action_covers_read_write_delete() {
        let mut enforcer = create_enforcer().await;

        enforcer
            .add_policy(vec![
                "admin".to_string(),
                "default".to_string(),
                "/api/v1/admin/**".to_string(),
                "manage".to_string(),
            ])
            .await
            .unwrap();

        enforcer
            .add_role_for_user("ops-admin", "admin", Some("default"))
            .await
            .unwrap();

        assert!(enforcer
            .enforce(("ops-admin", "default", "/api/v1/admin/channels", "read"))
            .unwrap());
        assert!(enforcer
            .enforce(("ops-admin", "default", "/api/v1/admin/channels", "write"))
            .unwrap());
        assert!(enforcer
            .enforce(("ops-admin", "default", "/api/v1/admin/channels", "delete"))
            .unwrap());
    }

    #[tokio::test]
    async fn test_multi_tenant_isolation() {
        let mut enforcer = create_enforcer().await;

        // 租户 A 的管理员
        enforcer
            .add_policy(vec![
                "admin".to_string(),
                "tenant-a".to_string(),
                "/api/v1/**".to_string(),
                "*".to_string(),
            ])
            .await
            .unwrap();

        // 租户 B 的管理员
        enforcer
            .add_policy(vec![
                "admin".to_string(),
                "tenant-b".to_string(),
                "/api/v1/**".to_string(),
                "*".to_string(),
            ])
            .await
            .unwrap();

        enforcer
            .add_role_for_user("user-a", "admin", Some("tenant-a"))
            .await
            .unwrap();
        enforcer
            .add_role_for_user("user-b", "admin", Some("tenant-b"))
            .await
            .unwrap();

        // 用户只能访问自己租户的资源
        assert!(enforcer
            .enforce(("user-a", "tenant-a", "/api/v1/users", "read"))
            .unwrap());
        assert!(!enforcer
            .enforce(("user-a", "tenant-b", "/api/v1/users", "read"))
            .unwrap());

        assert!(enforcer
            .enforce(("user-b", "tenant-b", "/api/v1/users", "read"))
            .unwrap());
        assert!(!enforcer
            .enforce(("user-b", "tenant-a", "/api/v1/users", "read"))
            .unwrap());
    }

    #[tokio::test]
    async fn test_super_admin_cross_tenant() {
        let mut enforcer = create_enforcer().await;

        // 超级管理员可以访问任何租户
        // 注意：需要使用 god 直接作为主体，而不是通过角色
        // 因为 g(god, super_admin, tenant-a) 不会匹配 g(god, super_admin, *)
        enforcer
            .add_policy(vec![
                "god".to_string(),
                "*".to_string(),
                "/**".to_string(),
                "*".to_string(),
            ])
            .await
            .unwrap();

        // 超级管理员可以访问任何租户（p.dom == "*" 匹配任何请求域）
        assert!(enforcer
            .enforce(("god", "tenant-a", "/api/v1/users", "delete"))
            .unwrap());
        assert!(enforcer
            .enforce(("god", "tenant-b", "/api/v1/settings", "write"))
            .unwrap());
        assert!(enforcer
            .enforce(("god", "default", "/admin/system", "manage"))
            .unwrap());
    }

    #[tokio::test]
    async fn test_super_admin_via_role_inheritance() {
        let mut enforcer = create_enforcer().await;

        // 使用 g2 角色继承让 super_admin 成为所有域的管理员
        // 首先定义 admin 在各域的权限
        enforcer
            .add_policies(vec![
                vec![
                    "admin".to_string(),
                    "tenant-a".to_string(),
                    "/api/**".to_string(),
                    "*".to_string(),
                ],
                vec![
                    "admin".to_string(),
                    "tenant-b".to_string(),
                    "/api/**".to_string(),
                    "*".to_string(),
                ],
            ])
            .await
            .unwrap();

        // 使用 g2 让 super_admin 继承 admin 角色
        enforcer
            .add_named_grouping_policy(
                "g2",
                vec![
                    "super_admin".to_string(),
                    "admin".to_string(),
                    "tenant-a".to_string(),
                ],
            )
            .await
            .unwrap();
        enforcer
            .add_named_grouping_policy(
                "g2",
                vec![
                    "super_admin".to_string(),
                    "admin".to_string(),
                    "tenant-b".to_string(),
                ],
            )
            .await
            .unwrap();

        // 为用户分配 super_admin 角色
        enforcer
            .add_role_for_user("boss", "super_admin", Some("tenant-a"))
            .await
            .unwrap();
        enforcer
            .add_role_for_user("boss", "super_admin", Some("tenant-b"))
            .await
            .unwrap();

        // 验证 boss 可以访问两个租户
        assert!(enforcer
            .enforce(("boss", "tenant-a", "/api/users", "read"))
            .unwrap());
        assert!(enforcer
            .enforce(("boss", "tenant-b", "/api/users", "write"))
            .unwrap());
    }

    #[tokio::test]
    async fn test_keymatch2_patterns() {
        let mut enforcer = create_enforcer().await;

        // 测试各种 keyMatch2 模式
        enforcer
            .add_policies(vec![
                // /users/:id 模式
                vec![
                    "viewer".to_string(),
                    "default".to_string(),
                    "/api/v1/users/:id".to_string(),
                    "read".to_string(),
                ],
                // /users/:id/* 模式
                vec![
                    "editor".to_string(),
                    "default".to_string(),
                    "/api/v1/users/:id/*".to_string(),
                    "write".to_string(),
                ],
                // /** 深度通配符
                vec![
                    "admin".to_string(),
                    "default".to_string(),
                    "/api/v1/**".to_string(),
                    "*".to_string(),
                ],
            ])
            .await
            .unwrap();

        enforcer
            .add_role_for_user("user-1", "viewer", Some("default"))
            .await
            .unwrap();
        enforcer
            .add_role_for_user("user-2", "editor", Some("default"))
            .await
            .unwrap();
        enforcer
            .add_role_for_user("user-3", "admin", Some("default"))
            .await
            .unwrap();

        // viewer 只能读取单个用户
        assert!(enforcer
            .enforce(("user-1", "default", "/api/v1/users/123", "read"))
            .unwrap());
        assert!(!enforcer
            .enforce(("user-1", "default", "/api/v1/users/123/profile", "read"))
            .unwrap());

        // editor 可以修改用户的子资源
        assert!(enforcer
            .enforce(("user-2", "default", "/api/v1/users/123/profile", "write"))
            .unwrap());
        assert!(enforcer
            .enforce(("user-2", "default", "/api/v1/users/456/settings", "write"))
            .unwrap());

        // admin 可以访问任何资源
        assert!(enforcer
            .enforce(("user-3", "default", "/api/v1/users", "read"))
            .unwrap());
        assert!(enforcer
            .enforce((
                "user-3",
                "default",
                "/api/v1/settings/system/advanced",
                "delete"
            ))
            .unwrap());
    }

    #[tokio::test]
    async fn test_role_management() {
        let mut enforcer = create_enforcer().await;

        // 添加策略
        enforcer
            .add_policy(vec![
                "admin".to_string(),
                "default".to_string(),
                "/admin/**".to_string(),
                "*".to_string(),
            ])
            .await
            .unwrap();

        // 分配角色
        let assigned = enforcer
            .add_role_for_user("user-1", "admin", Some("default"))
            .await
            .unwrap();
        assert!(assigned);

        // 验证角色
        let roles = enforcer.get_roles_for_user("user-1", Some("default"));
        assert!(roles.contains(&"admin".to_string()));

        // 验证权限
        assert!(enforcer
            .enforce(("user-1", "default", "/admin/dashboard", "read"))
            .unwrap());

        // 移除角色
        let removed = enforcer
            .delete_role_for_user("user-1", "admin", Some("default"))
            .await
            .unwrap();
        assert!(removed);

        // 验证权限已移除
        assert!(!enforcer
            .enforce(("user-1", "default", "/admin/dashboard", "read"))
            .unwrap());
    }
}

// ============================================================================
// Repository 集成测试 (需要数据库连接)
// ============================================================================

#[cfg(feature = "diesel-backend")]
mod repository_tests {
    use super::*;

    fn try_get_test_repository() -> Option<DieselCasbinRepository> {
        init_test_env();

        // 检查数据库 URL 是否设置
        if env::var("DATABASE_URL").is_err() {
            println!("⚠️ Skipping repository tests: DATABASE_URL not set");
            return None;
        }

        // 尝试创建连接池，返回 None 表示跳过
        match db::establish_connection_pool() {
            Ok(pool) => Some(DieselCasbinRepository::new(pool)),
            Err(e) => {
                println!("⚠️ Skipping repository tests: {}", e);
                None
            }
        }
    }

    #[tokio::test]
    async fn test_save_and_load_policies() {
        let repo = match try_get_test_repository() {
            Some(r) => r,
            None => return,
        };

        // 清除现有策略
        let _ = repo.clear_policies().await;

        // 保存策略
        let rule = CasbinRule::new_policy("test-role", "test-domain", "/test/path", "read");
        repo.save_policy(rule.clone()).await.unwrap();

        // 加载策略
        let policies = repo.load_policies().await.unwrap();
        assert!(policies
            .iter()
            .any(|p| p.v0 == "test-role" && p.v2 == "/test/path"));

        // 清理
        repo.remove_policy(rule).await.unwrap();
    }

    #[tokio::test]
    #[ignore]
    async fn test_role_assignment() {
        let repo = match try_get_test_repository() {
            Some(r) => r,
            None => return,
        };

        let user_id = "test-user-12345";
        let role = "test-admin";
        let domain = "test-domain";

        // 分配角色
        repo.add_role_for_user(user_id, role, domain).await.unwrap();

        // 验证角色
        let roles = repo.get_roles_for_user(user_id, domain).await.unwrap();
        assert!(roles.contains(&role.to_string()));

        // 移除角色
        repo.remove_role_for_user(user_id, role, domain)
            .await
            .unwrap();

        // 验证移除
        let roles = repo.get_roles_for_user(user_id, domain).await.unwrap();
        assert!(!roles.contains(&role.to_string()));
    }

    #[tokio::test]
    #[ignore]
    async fn test_find_policies_with_filter() {
        let repo = match try_get_test_repository() {
            Some(r) => r,
            None => return,
        };

        // 保存多个策略
        let rules = vec![
            CasbinRule::new_policy("role-a", "domain-1", "/path-a", "read"),
            CasbinRule::new_policy("role-b", "domain-1", "/path-b", "write"),
            CasbinRule::new_policy("role-a", "domain-2", "/path-c", "read"),
        ];

        for rule in &rules {
            let _ = repo.save_policy(rule.clone()).await;
        }

        // 按域过滤
        let filter = CasbinFilter {
            ptype: Some("p".to_string()),
            domain: Some("domain-1".to_string()),
            ..Default::default()
        };

        let filtered = repo.find_policies(filter).await.unwrap();
        assert!(filtered.iter().all(|p| p.v1 == "domain-1"));

        // 清理
        for rule in rules {
            let _ = repo.remove_policy(rule).await;
        }
    }

    #[tokio::test]
    #[ignore]
    async fn test_batch_operations() {
        let repo = match try_get_test_repository() {
            Some(r) => r,
            None => return,
        };

        let rules = vec![
            CasbinRule::new_policy("batch-role-1", "batch-domain", "/batch/1", "read"),
            CasbinRule::new_policy("batch-role-2", "batch-domain", "/batch/2", "write"),
            CasbinRule::new_policy("batch-role-3", "batch-domain", "/batch/3", "delete"),
        ];

        // 批量保存
        repo.save_policies(rules.clone()).await.unwrap();

        // 验证
        let filter = CasbinFilter {
            domain: Some("batch-domain".to_string()),
            ..Default::default()
        };
        let loaded = repo.find_policies(filter).await.unwrap();
        assert!(loaded.len() >= 3);

        // 批量删除
        repo.remove_policies(rules).await.unwrap();
    }
}

// ============================================================================
// API 集成测试 (需要运行服务器)
// ============================================================================

#[cfg(test)]
mod api_tests {
    // API 测试需要启动服务器，这里只提供测试框架
    // 实际测试可以使用 actix-web-test 或 reqwest

    #[test]
    fn test_api_placeholder() {
        // TODO: 使用 actix-web test 框架进行 API 测试
        // 参考: https://actix.rs/docs/testing
        assert!(true);
    }
}
