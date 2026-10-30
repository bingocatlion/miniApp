#![cfg(feature = "scylla-backend")]

use mp_server::repository::scylla_impl::{
    init_schema, ScyllaTenantAppMappingRepository, ScyllaTenantRepository,
};
use mp_server::repository::{
    NewTenantEntity, Pagination, RepositoryError, TenantAppMappingFilter,
    TenantAppMappingRepository, TenantRepository,
};
use scylla::client::session::Session;
use scylla::client::session_builder::SessionBuilder;
use std::env;
use std::sync::Arc;
use uuid::Uuid;

fn unique_i64(offset: i64) -> i64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let bounded = (nanos % 9_000_000_000_000_000_000u128) as i64;
    bounded.saturating_add(offset).saturating_add(1_000_000)
}

fn keyspace_name() -> String {
    format!("uak_tenant_app_mapping_{}", unique_i64(0))
}

async fn scylla_session() -> Option<(Arc<Session>, String)> {
    let require_scylla = env::var("TENANT_APP_MAPPING_SCYLLA_REQUIRED")
        .or_else(|_| env::var("P2P_CALL_SCYLLA_REQUIRED"))
        .is_ok();
    let contact_points =
        env::var("SCYLLA_CONTACT_POINTS").unwrap_or_else(|_| "127.0.0.1:9042".to_string());
    let nodes: Vec<&str> = contact_points.split(',').collect();
    let admin_session = match SessionBuilder::new().known_nodes(&nodes).build().await {
        Ok(session) => session,
        Err(err) => {
            if require_scylla {
                panic!("Scylla tenant app mapping test requires a live database: {err:?}");
            }
            println!("Skipping Scylla tenant app mapping test: {err:?}");
            return None;
        }
    };
    let keyspace = keyspace_name();
    admin_session
        .query_unpaged(
            format!(
                "CREATE KEYSPACE IF NOT EXISTS {keyspace} \
                 WITH replication = {{'class': 'SimpleStrategy', 'replication_factor': 1}}"
            ),
            &[],
        )
        .await
        .expect("create scylla tenant app mapping keyspace");

    let session = SessionBuilder::new()
        .known_nodes(&nodes)
        .use_keyspace(&keyspace, true)
        .build()
        .await
        .expect("create scylla tenant app mapping session");
    init_schema(&session)
        .await
        .expect("init scylla tenant schema");
    Some((Arc::new(session), keyspace))
}

#[tokio::test]
async fn tenant_app_mapping_scylla_crud_and_negative_scope_use_real_database() {
    let Some((session, keyspace)) = scylla_session().await else {
        return;
    };
    let tenant_repo = ScyllaTenantRepository::new(session.clone());
    let mapping_repo = ScyllaTenantAppMappingRepository::new(session.clone());
    let tenant_id = Uuid::new_v4();
    let tenant_name = format!("Scylla Tenant {}", unique_i64(1));
    let tenant_domain = format!("tenant-{}.example", unique_i64(2));
    tenant_repo
        .create(NewTenantEntity {
            id: tenant_id,
            name: tenant_name.clone(),
            domain: tenant_domain.clone(),
            config: None,
            status: Some("active".to_string()),
        })
        .await
        .expect("create scylla tenant");

    let negative_app_id = -unique_i64(10);
    let positive_app_id = unique_i64(20);
    mapping_repo
        .upsert(tenant_id, negative_app_id, Some("tenant-local".to_string()))
        .await
        .expect("upsert negative scylla tenant app mapping");
    mapping_repo
        .upsert(tenant_id, positive_app_id, Some("platform".to_string()))
        .await
        .expect("upsert positive scylla tenant app mapping");

    let list = mapping_repo
        .list(
            TenantAppMappingFilter {
                tenant_id: Some(tenant_id),
                app_id: None,
                search: Some("tenant-local".to_string()),
            },
            Pagination::new(1, 20),
        )
        .await
        .expect("list scylla tenant app mappings");
    assert_eq!(list.total, 1);
    let item = list.items.first().expect("one scylla mapping");
    assert_eq!(item.tenant_id, tenant_id);
    assert_eq!(item.tenant_name, tenant_name);
    assert_eq!(item.tenant_domain, tenant_domain);
    assert_eq!(item.tenant_status, "active");
    assert_eq!(item.app_id, negative_app_id);

    let negative_ids = mapping_repo
        .list_negative_app_ids()
        .await
        .expect("list scylla negative app ids");
    assert!(negative_ids.contains(&negative_app_id));
    assert!(!negative_ids.contains(&positive_app_id));

    let index_result = session
        .query_unpaged(
            "SELECT app_id FROM tenant_app_negative_app_ids WHERE scope = ?",
            ("tenant-local",),
        )
        .await
        .expect("query scylla negative app id index");
    let index_rows = index_result
        .into_rows_result()
        .expect("read scylla negative app id index rows");
    let indexed_app_ids = index_rows
        .rows::<(i64,)>()
        .expect("decode scylla negative app id index rows")
        .map(|row| row.expect("decode scylla negative app id index row").0)
        .collect::<Vec<_>>();
    assert!(indexed_app_ids.contains(&negative_app_id));
    assert!(!indexed_app_ids.contains(&positive_app_id));

    let missing_tenant = mapping_repo
        .upsert(Uuid::new_v4(), -unique_i64(30), None)
        .await;
    assert!(matches!(missing_tenant, Err(RepositoryError::NotFound(_))));

    assert_eq!(
        mapping_repo
            .delete(tenant_id, negative_app_id)
            .await
            .expect("delete existing scylla mapping"),
        1
    );
    let negative_ids_after_delete = mapping_repo
        .list_negative_app_ids()
        .await
        .expect("list scylla negative app ids after delete");
    assert!(!negative_ids_after_delete.contains(&negative_app_id));

    assert_eq!(
        mapping_repo
            .delete(tenant_id, negative_app_id)
            .await
            .expect("delete missing scylla mapping"),
        0
    );

    session
        .query_unpaged(format!("DROP KEYSPACE IF EXISTS {keyspace}"), &[])
        .await
        .expect("drop scylla tenant app mapping keyspace");
}
