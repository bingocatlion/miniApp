#![allow(dead_code)]

//! 租户服务模块

use casbin::{CoreApi, Enforcer};
use std::sync::Arc;
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::errors::ErrorCode;
use crate::models::{NewTenant, Tenant, TenantQuery, TenantResponse, UpdateTenant};
use crate::repository::{
    NewTenantEntity, Pagination, RepositoryError, TenantEntity, TenantFilter, TenantRepository,
    UpdateTenantEntity,
};

/// 租户服务
#[derive(Clone)]
pub struct TenantService {
    repository: Arc<dyn TenantRepository>,
    policy_enforcer: Option<Arc<RwLock<Enforcer>>>,
}

impl TenantService {
    pub fn new(repository: Arc<dyn TenantRepository>) -> Self {
        Self {
            repository,
            policy_enforcer: None,
        }
    }

    /// Initializes catalog policies for tenants created by the platform API.
    pub fn with_policy_catalog(mut self, enforcer: Arc<RwLock<Enforcer>>) -> Self {
        self.policy_enforcer = Some(enforcer);
        self
    }

    fn to_model(entity: TenantEntity) -> Tenant {
        Tenant {
            id: entity.id,
            name: entity.name,
            domain: entity.domain,
            config: entity.config,
            status: entity.status,
            created_at: entity.created_at,
            updated_at: entity.updated_at,
        }
    }

    fn map_repository_error(err: RepositoryError) -> ErrorCode {
        match err {
            RepositoryError::NotFound(_) => ErrorCode::TenantNotFound,
            RepositoryError::AlreadyExists(_) | RepositoryError::Validation(_) => {
                ErrorCode::InvalidParams
            }
            _ => ErrorCode::General,
        }
    }

    /// 创建租户
    pub async fn create_tenant(&self, new_tenant: NewTenant) -> Result<Uuid, ErrorCode> {
        if self
            .repository
            .find_by_domain(&new_tenant.domain)
            .await
            .map_err(Self::map_repository_error)?
            .is_some()
        {
            return Err(ErrorCode::InvalidParams);
        }

        let tenant = NewTenantEntity {
            id: Uuid::new_v4(),
            name: new_tenant.name,
            domain: new_tenant.domain,
            config: new_tenant.config,
            status: new_tenant.status,
        };
        let tenant = if let Some(enforcer) = &self.policy_enforcer {
            let created = self
                .repository
                .create_with_policy_catalog(tenant)
                .await
                .map_err(Self::map_repository_error)?;
            if let Err(error) = enforcer.write().await.load_policy().await {
                tracing::error!(tenant_id = %created.id, %error, "reload Casbin after tenant creation failed");
            }
            created
        } else {
            self.repository
                .create(tenant)
                .await
                .map_err(Self::map_repository_error)?
        };

        Ok(tenant.id)
    }

    /// 获取租户
    pub async fn get_tenant(&self, tenant_id: Uuid) -> Result<Tenant, ErrorCode> {
        let tenant = self
            .repository
            .find_by_id(tenant_id)
            .await
            .map_err(Self::map_repository_error)?
            .ok_or(ErrorCode::TenantNotFound)?;
        Ok(Self::to_model(tenant))
    }

    /// 根据 domain 获取租户
    pub async fn get_tenant_by_domain(&self, domain: &str) -> Result<Tenant, ErrorCode> {
        let tenant = self
            .repository
            .find_by_domain(domain)
            .await
            .map_err(Self::map_repository_error)?
            .ok_or(ErrorCode::TenantNotFound)?;
        Ok(Self::to_model(tenant))
    }

    /// 更新租户
    pub async fn update_tenant(
        &self,
        tenant_id: Uuid,
        update: UpdateTenant,
    ) -> Result<(), ErrorCode> {
        if let Some(domain) = update.domain.as_deref() {
            if let Some(existing) = self
                .repository
                .find_by_domain(domain)
                .await
                .map_err(Self::map_repository_error)?
            {
                if existing.id != tenant_id {
                    return Err(ErrorCode::InvalidParams);
                }
            }
        }

        self.repository
            .update(
                tenant_id,
                UpdateTenantEntity {
                    name: update.name,
                    domain: update.domain,
                    config: update.config,
                    status: update.status,
                },
            )
            .await
            .map_err(Self::map_repository_error)?;

        Ok(())
    }

    /// 删除租户 (硬删除，需要确保没有关联数据)
    pub async fn delete_tenant(&self, tenant_id: Uuid) -> Result<(), ErrorCode> {
        if self
            .repository
            .find_by_id(tenant_id)
            .await
            .map_err(Self::map_repository_error)?
            .is_none()
        {
            return Err(ErrorCode::TenantNotFound);
        }

        self.repository
            .delete(tenant_id)
            .await
            .map_err(Self::map_repository_error)?;

        Ok(())
    }

    /// 获取租户列表
    pub async fn list_tenants(
        &self,
        query: &TenantQuery,
    ) -> Result<(Vec<TenantResponse>, i64), ErrorCode> {
        let page = query.page.unwrap_or(1).max(1) as u32;
        let page_size = query.page_size.unwrap_or(20).clamp(1, 100) as u32;

        let paged = self
            .repository
            .list(
                TenantFilter {
                    name: None,
                    domain: None,
                    status: query.status.clone(),
                    search: query.search.clone(),
                },
                Pagination { page, page_size },
            )
            .await
            .map_err(Self::map_repository_error)?;

        let responses: Vec<TenantResponse> = paged
            .items
            .into_iter()
            .map(Self::to_model)
            .map(TenantResponse::from)
            .collect();

        Ok((responses, paged.total))
    }
}
