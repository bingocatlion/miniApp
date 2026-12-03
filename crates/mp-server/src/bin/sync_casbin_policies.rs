use std::collections::BTreeSet;
use std::env;
use std::sync::Arc;

use casbin::{CoreApi, DefaultModel, Enforcer};
use dotenvy::dotenv;
use mp_server::repository::{
    DatabaseManager, DelegatingCasbinRepository, Pagination, TenantFilter,
};
use mp_server::services::casbin::CasbinService;
use mp_server::services::casbin_adapter::DatabaseAdapter;
use tokio::sync::RwLock;

fn normalize_domain(value: &str) -> Option<String> {
    let normalized = value.trim();
    if normalized.is_empty() || normalized == "*" {
        return None;
    }
    Some(normalized.to_string())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    dotenv().ok();

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let casbin_model =
        env::var("CASBIN_MODEL_PATH").unwrap_or_else(|_| "casbin/model.conf".to_string());

    let db_manager = DatabaseManager::from_env().await?;
    let tenant_repo = db_manager.tenant_repository();

    let casbin_repo = Arc::new(DelegatingCasbinRepository::new(
        db_manager.casbin_repository(),
    ));
    let adapter = DatabaseAdapter::new(casbin_repo.clone());

    let model = DefaultModel::from_file(&casbin_model).await?;
    let enforcer = Enforcer::new(model, adapter).await?;
    let enforcer = Arc::new(RwLock::new(enforcer));

    let backend = db_manager.backend();
    let casbin_service = CasbinService::new(enforcer, casbin_repo).with_backend(backend);
    #[cfg(feature = "diesel-backend")]
    if let Some(pool) = db_manager.diesel_pool().cloned() {
        use mp_server::repository::diesel_impl::DieselCasbinRepository;
        let tenants = DieselCasbinRepository::catalog_tenants(pool).await?;
        casbin_service
            .init_platform_policies()
            .await
            .map_err(|err| format!("Failed to sync global Casbin policies: {err:?}"))?;
        casbin_service
            .init_catalog_for_tenants(&tenants)
            .await
            .map_err(|err| format!("Failed to sync tenant Casbin policies: {err:?}"))?;
        println!(
            "Casbin policy sync completed for {} tenants.",
            tenants.len()
        );
        return Ok(());
    }

    let mut domains = BTreeSet::new();
    domains.insert("default".to_string());
    match casbin_service.list_domains().await {
        Ok(list) => {
            for domain in list {
                if let Some(domain) = normalize_domain(&domain) {
                    domains.insert(domain);
                }
            }
        }
        Err(err) => {
            log::warn!("Failed to list policy domains before sync: {:?}", err);
        }
    }

    let mut page = 1u32;
    const PAGE_SIZE: u32 = 200;
    loop {
        let result = tenant_repo
            .list(
                TenantFilter::default(),
                Pagination {
                    page,
                    page_size: PAGE_SIZE,
                },
            )
            .await;

        let paged = match result {
            Ok(value) => value,
            Err(err) => {
                log::warn!(
                    "Failed to list tenant domains before policy sync: {:?}, skip tenant domain expansion",
                    err
                );
                break;
            }
        };

        if paged.items.is_empty() {
            break;
        }

        for item in paged.items {
            if let Some(domain) = normalize_domain(&item.domain) {
                domains.insert(domain);
            }
        }

        if (page as i64 * PAGE_SIZE as i64) >= paged.total {
            break;
        }
        page += 1;
    }

    for domain in &domains {
        casbin_service
            .init_default_policies(domain)
            .await
            .map_err(|err| {
                format!(
                    "Failed to sync default policies for domain '{}': {:?}",
                    domain, err
                )
            })?;
        log::info!("Synced default policies for domain: {}", domain);
    }

    println!(
        "Casbin policy sync completed. Synced domains: {}",
        domains.into_iter().collect::<Vec<_>>().join(", ")
    );

    Ok(())
}
