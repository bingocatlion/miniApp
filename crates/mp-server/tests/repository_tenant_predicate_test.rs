//! f2 task 7.5: every method of the tenant and file repositories passes `assert_tenant_predicate!` (tenant-scoped
//! statements carry a tenant predicate; cross-tenant lookups run as system transactions).

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use mp_server::assert_tenant_predicate;
use mp_server::repository::diesel_impl::{DieselFileRepository, DieselTenantRepository};
use mp_server::repository::{
    FileFilter, FileRepository, NewFileEntity, NewTenantEntity, Pagination, TenantFilter,
    TenantRepository, UpdateFileEntity, UpdateTenantEntity,
};
use uuid::Uuid;

const T: Uuid = Uuid::from_u128(0x75_0001);
const UPLOADER: i64 = 7_750_001;

fn pool() -> mp_server::db::DbPool {
    pg_test_db::fresh_pool_with_setup(
        "repo_predicate",
        1,
        &format!(
            "INSERT INTO public.tenants (id, name, domain) VALUES ('{T}', 'pred', 'pred.test'); \
             INSERT INTO public.users (id, tenant_id, username, email, password_hash) \
             VALUES ({UPLOADER}, '{T}', 'pred', 'pred@x.test', 'h');"
        ),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn tenant_repository_methods_carry_tenant_predicates() {
    let pool = pool();
    let repo = DieselTenantRepository::new(pool.clone());
    let id = Uuid::from_u128(0x75_0002);
    assert_tenant_predicate!(pool, {
        repo.create(NewTenantEntity {
            id,
            name: "new".into(),
            domain: "new.test".into(),
            config: None,
            status: None,
        })
        .await
        .unwrap();
        assert!(repo.find_by_id(id).await.unwrap().is_some());
        assert!(repo.find_by_domain("new.test").await.unwrap().is_some());
        repo.update(
            id,
            UpdateTenantEntity {
                name: Some("renamed".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let page = repo
            .list(TenantFilter::default(), Pagination::new(1, 10))
            .await
            .unwrap();
        assert!(page.total >= 2);
        repo.delete(id).await.unwrap();
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn file_repository_methods_carry_tenant_predicates() {
    let pool = pool();
    let repo = DieselFileRepository::new(pool.clone());
    let mut new_file = NewFileEntity::new(
        T,
        UPLOADER,
        "pred-file-1".into(),
        "a.bin".into(),
        3,
        "0123456789abcdef0123456789abcdef".into(),
        "b".into(),
        "p".into(),
    );
    new_file.upload_status = mp_server::repository::UploadStatus::Completed;
    assert_tenant_predicate!(pool, {
        let created = repo.create(new_file).await.unwrap();
        assert!(repo.find_by_id(created.id).await.unwrap().is_some());
        assert!(repo.find_by_file_id("pred-file-1").await.unwrap().is_some());
        assert!(repo
            .find_by_md5(T, "b", "0123456789abcdef0123456789abcdef")
            .await
            .unwrap()
            .is_some());
        repo.update(
            created.id,
            UpdateFileEntity {
                storage_path: Some("p2".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        repo.update_uploaded_parts(created.id, 1).await.unwrap();
        let scoped = repo
            .list(
                FileFilter {
                    tenant_id: Some(T),
                    ..Default::default()
                },
                Pagination::new(1, 10),
            )
            .await
            .unwrap();
        assert_eq!(scoped.total, 1);
        let by_uploader = repo
            .list_by_uploader(UPLOADER, Pagination::new(1, 10))
            .await
            .unwrap();
        assert_eq!(by_uploader.total, 1);
        repo.soft_delete(created.id).await.unwrap();
        assert!(repo.find_by_id(created.id).await.unwrap().is_none());
    });
}
