//! Backend-generic repository contracts (ADR-0022 "parity by construction").
//!
//! Each `*_contract` function takes trait objects only, so the SAME assertions run against PostgreSQL
//! (diesel) and ScyllaDB repositories from `tests/storage_parity_contract_test.rs`. Backend-specific
//! behaviour (restart durability, LWT fencing, sharded due indexes, slow-query log labels) stays in the
//! per-backend suites. Callers pass unique ids/names so contracts can share one database or keyspace.

#![allow(dead_code)]

use mp_server::repository::{
    NewTenantEntity, NewUserEntity, Pagination, TenantRepository, UpdateTenantEntity,
    UpdateUserEntity, UserFilter, UserRepository,
};
use serde_json::json;
use uuid::Uuid;

/// Unique suffix for names/ids so repeated runs on one store never collide.
pub fn unique_suffix() -> String {
    Uuid::new_v4().simple().to_string()[..12].to_string()
}

/// Positive i64 id derived from a fresh UUID (user ids are caller-allocated in both backends).
pub fn unique_i64() -> i64 {
    (Uuid::new_v4().as_u128() as i64 & 0x3FFF_FFFF_FFFF_FFFF).max(1)
}

/// TenantRepository: create, read by id and by domain, update, delete.
pub async fn tenant_crud_contract(repo: &dyn TenantRepository) {
    let suffix = unique_suffix();
    let id = Uuid::new_v4();
    let domain = format!("parity-{suffix}.example");
    let created = repo
        .create(NewTenantEntity {
            id,
            name: format!("Parity Tenant {suffix}"),
            domain: domain.clone(),
            config: Some(json!({"region": "ap-southeast", "max_users": 16})),
            status: Some("active".to_string()),
        })
        .await
        .expect("create tenant");
    assert_eq!(created.id, id);
    assert_eq!(created.domain, domain);
    assert_eq!(created.status.as_deref(), Some("active"));
    assert_eq!(
        created.config,
        Some(json!({"region": "ap-southeast", "max_users": 16}))
    );

    let by_id = repo
        .find_by_id(id)
        .await
        .expect("find tenant by id")
        .expect("tenant exists");
    assert_eq!(by_id.name, format!("Parity Tenant {suffix}"));
    let by_domain = repo
        .find_by_domain(&domain)
        .await
        .expect("find tenant by domain")
        .expect("tenant found by domain");
    assert_eq!(by_domain.id, id);
    assert!(repo
        .find_by_domain(&format!("missing-{suffix}.example"))
        .await
        .expect("find missing domain")
        .is_none());
    assert!(repo
        .find_by_id(Uuid::new_v4())
        .await
        .expect("find missing id")
        .is_none());

    let updated = repo
        .update(
            id,
            UpdateTenantEntity {
                name: Some(format!("Renamed {suffix}")),
                domain: None,
                config: None,
                status: Some("suspended".to_string()),
            },
        )
        .await
        .expect("update tenant");
    assert_eq!(updated.name, format!("Renamed {suffix}"));
    assert_eq!(updated.domain, domain, "unchanged fields are kept");
    assert_eq!(updated.status.as_deref(), Some("suspended"));
    assert_eq!(
        updated.config,
        Some(json!({"region": "ap-southeast", "max_users": 16}))
    );
    assert!(updated.updated_at >= created.updated_at);

    repo.delete(id).await.expect("delete tenant");
    assert!(repo
        .find_by_id(id)
        .await
        .expect("find deleted tenant")
        .is_none());
    assert!(repo
        .find_by_domain(&domain)
        .await
        .expect("find deleted domain")
        .is_none());
}

/// UserRepository: create, lookups (id, username, email, global username), existence checks, update,
/// username change, tenant-scoped list and soft delete (deleted users disappear from every read).
pub async fn user_lifecycle_contract(tenants: &dyn TenantRepository, users: &dyn UserRepository) {
    let suffix = unique_suffix();
    let tenant_id = Uuid::new_v4();
    tenants
        .create(NewTenantEntity {
            id: tenant_id,
            name: format!("Parity Users {suffix}"),
            domain: format!("users-{suffix}.example"),
            config: None,
            status: Some("active".to_string()),
        })
        .await
        .expect("create tenant for users");
    let other_tenant = Uuid::new_v4();

    let id = unique_i64();
    let username = format!("alice_{suffix}");
    let email = format!("alice_{suffix}@example.test");
    let created = users
        .create(NewUserEntity {
            id,
            tenant_id,
            username: username.clone(),
            email: email.clone(),
            password_hash: "argon2-test-hash".to_string(),
            real_name: Some("Alice Parity".to_string()),
            avatar: None,
            phone: Some("+10000000000".to_string()),
            is_active: true,
        })
        .await
        .expect("create user");
    assert_eq!(created.id, id);
    assert_eq!(created.tenant_id, tenant_id);
    assert!(created.deleted_at.is_none());

    let second_id = unique_i64();
    users
        .create(NewUserEntity {
            id: second_id,
            tenant_id,
            username: format!("bob_{suffix}"),
            email: format!("bob_{suffix}@example.test"),
            password_hash: "argon2-test-hash".to_string(),
            real_name: None,
            avatar: None,
            phone: None,
            is_active: false,
        })
        .await
        .expect("create second user");

    assert_eq!(
        users
            .find_by_id(id)
            .await
            .expect("find by id")
            .expect("user")
            .username,
        username
    );
    assert_eq!(
        users
            .find_by_username(tenant_id, &username)
            .await
            .expect("by username")
            .expect("user")
            .id,
        id
    );
    assert!(
        users
            .find_by_username(other_tenant, &username)
            .await
            .expect("by username other tenant")
            .is_none(),
        "username lookups are tenant scoped"
    );
    assert_eq!(
        users
            .find_by_email(tenant_id, &email)
            .await
            .expect("by email")
            .expect("user")
            .id,
        id
    );
    assert_eq!(
        users
            .find_by_username_global(&username)
            .await
            .expect("global")
            .expect("user")
            .id,
        id
    );
    assert!(users
        .username_exists(tenant_id, &username)
        .await
        .expect("username exists"));
    assert!(!users
        .username_exists(other_tenant, &username)
        .await
        .expect("other tenant"));
    assert!(users
        .email_exists(tenant_id, &email)
        .await
        .expect("email exists"));
    assert!(!users
        .email_exists(tenant_id, &format!("nobody_{suffix}@example.test"))
        .await
        .expect("missing email"));

    let updated = users
        .update(
            id,
            UpdateUserEntity {
                email: None,
                real_name: Some("Alice Renamed".to_string()),
                avatar: Some("avatar://parity".to_string()),
                phone: None,
                is_active: Some(false),
                password_hash: None,
            },
        )
        .await
        .expect("update user");
    assert_eq!(updated.real_name.as_deref(), Some("Alice Renamed"));
    assert_eq!(updated.avatar.as_deref(), Some("avatar://parity"));
    assert_eq!(
        updated.phone.as_deref(),
        Some("+10000000000"),
        "unchanged fields are kept"
    );
    assert!(!updated.is_active);
    assert_eq!(updated.email, email);

    let renamed = format!("alice2_{suffix}");
    let after_rename = users
        .update_username(id, &renamed)
        .await
        .expect("update username");
    assert_eq!(after_rename.username, renamed);
    assert!(users
        .find_by_username(tenant_id, &username)
        .await
        .expect("old name")
        .is_none());
    assert_eq!(
        users
            .find_by_username(tenant_id, &renamed)
            .await
            .expect("new name")
            .expect("user")
            .id,
        id
    );

    let listed = users
        .list(
            UserFilter {
                tenant_id: Some(tenant_id),
                ..UserFilter::default()
            },
            Pagination::new(1, 50),
        )
        .await
        .expect("list tenant users");
    let mut ids: Vec<i64> = listed.items.iter().map(|u| u.id).collect();
    ids.sort_unstable();
    let mut want = vec![id, second_id];
    want.sort_unstable();
    assert_eq!(ids, want, "list is tenant scoped");
    assert_eq!(listed.total, 2);

    users.soft_delete(id).await.expect("soft delete");
    assert!(users.find_by_id(id).await.expect("find deleted").is_none());
    assert!(users
        .find_by_username(tenant_id, &renamed)
        .await
        .expect("deleted by name")
        .is_none());
    assert!(users
        .find_by_email(tenant_id, &email)
        .await
        .expect("deleted by email")
        .is_none());
    let after_delete = users
        .list(
            UserFilter {
                tenant_id: Some(tenant_id),
                ..UserFilter::default()
            },
            Pagination::new(1, 50),
        )
        .await
        .expect("list after delete");
    assert_eq!(
        after_delete.items.iter().map(|u| u.id).collect::<Vec<_>>(),
        vec![second_id]
    );
    assert_eq!(after_delete.total, 1);
}
