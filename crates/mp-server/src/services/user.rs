#![allow(dead_code)]

//! 用户服务模块

use casbin::{Enforcer, RbacApi};
use std::{collections::HashSet, sync::Arc};
use uuid::Uuid;

use crate::audit::{AuditAction, AuditLog, AuditLogManager};
use crate::errors::ErrorCode;
use crate::models::{AccessCodesResponse, RegisterRequest, UpdateUser, UserInfo, UserQuery};
use crate::repository::{
    NewUserEntity, Pagination, RepositoryError, UpdateUserEntity, UserEntity, UserFilter,
    UserRepository,
};
use crate::services::auth::AuthService;

/// 注册时的用户 ID 分配器。IM 构建由 `ProtocolIdAllocator` 实现；默认构建无实现，回退时间戳 ID
/// （backend-copy-plan §9：services 不直接依赖 messaging）。
#[async_trait::async_trait]
pub trait UserIdAllocator: Send + Sync {
    async fn allocate_user_id(&self, app_id: i64) -> Result<i64, RepositoryError>;
}

#[cfg(feature = "im")]
#[async_trait::async_trait]
impl UserIdAllocator for crate::messaging::protocol_id_allocator::ProtocolIdAllocator {
    async fn allocate_user_id(&self, app_id: i64) -> Result<i64, RepositoryError> {
        crate::messaging::protocol_id_allocator::ProtocolIdAllocator::allocate_user_id(self, app_id)
            .await
    }
}

/// 用户服务
#[derive(Clone)]
pub struct UserService {
    auth_service: AuthService,
    repository: Arc<dyn UserRepository>,
    audit_manager: Option<Arc<AuditLogManager>>,
    protocol_id_allocator: Option<Arc<dyn UserIdAllocator>>,
}

impl UserService {
    pub fn new(
        auth_service: AuthService,
        repository: Arc<dyn UserRepository>,
        audit_manager: Option<Arc<AuditLogManager>>,
        protocol_id_allocator: Option<Arc<dyn UserIdAllocator>>,
    ) -> Self {
        Self {
            auth_service,
            repository,
            audit_manager,
            protocol_id_allocator,
        }
    }

    fn map_repository_error(err: RepositoryError) -> ErrorCode {
        match err {
            RepositoryError::NotFound(_) => ErrorCode::ResourceNotFound,
            RepositoryError::AlreadyExists(_) => ErrorCode::UserExists,
            RepositoryError::Validation(_) => ErrorCode::InvalidParams,
            _ => ErrorCode::General,
        }
    }

    fn to_user_info(entity: UserEntity) -> UserInfo {
        UserInfo {
            id: entity.id,
            username: entity.username,
            email: entity.email,
            real_name: entity.real_name,
            avatar: entity.avatar,
            tenant_id: entity.tenant_id,
            is_active: entity.is_active,
            created_at: entity.created_at,
            roles: vec![],
            desc: String::new(),
            home_path: None,
        }
    }

    /// 用户注册
    pub async fn register(
        &self,
        tenant_id: Uuid,
        req: &RegisterRequest,
    ) -> Result<UserInfo, ErrorCode> {
        if req.password != req.password_confirm {
            return Err(ErrorCode::PasswordMismatch);
        }

        if self
            .repository
            .username_exists(tenant_id, &req.username)
            .await
            .map_err(Self::map_repository_error)?
        {
            return Err(ErrorCode::UserExists);
        }

        if self
            .repository
            .email_exists(tenant_id, &req.email)
            .await
            .map_err(Self::map_repository_error)?
        {
            return Err(ErrorCode::UserExists);
        }

        let password_hash = self.auth_service.hash_password(&req.password)?;

        let allocated_user_id = if let Some(allocator) = &self.protocol_id_allocator {
            allocator
                .allocate_user_id(crate::config::get_default_app_id())
                .await
                .map_err(Self::map_repository_error)?
        } else {
            chrono::Utc::now().timestamp_millis()
        };

        let user = self
            .repository
            .create(NewUserEntity {
                id: allocated_user_id,
                tenant_id,
                username: req.username.clone(),
                email: req.email.clone(),
                password_hash,
                real_name: None,
                avatar: None,
                phone: None,
                is_active: true,
            })
            .await
            .map_err(Self::map_repository_error)?;

        if let Some(audit) = &self.audit_manager {
            let log = AuditLog::new(
                tenant_id,
                user.id,
                AuditAction::Register,
                "user".to_string(),
                Some(user.id.to_string()),
            )
            .with_success(true)
            .with_details(serde_json::json!({
                "username": &user.username,
                "email": &user.email
            }));

            let audit_clone = audit.clone();
            tokio::spawn(async move {
                audit_clone.log(log).await;
            });
        }

        Ok(Self::to_user_info(user))
    }

    /// 获取用户信息
    pub async fn get_info(&self, user_id: i64) -> Result<UserInfo, ErrorCode> {
        let user = self
            .repository
            .find_by_id(user_id)
            .await
            .map_err(Self::map_repository_error)?
            .ok_or(ErrorCode::ResourceNotFound)?;
        Ok(Self::to_user_info(user))
    }

    /// 获取用户信息（包含角色）
    pub async fn get_info_with_roles(
        &self,
        user_id: i64,
        tenant_domain: &str,
        enforcer: &mut Enforcer,
    ) -> Result<UserInfo, ErrorCode> {
        let mut user_info = self.get_info(user_id).await?;
        let roles = enforcer.get_roles_for_user(&user_id.to_string(), Some(tenant_domain));
        user_info.roles = roles;
        user_info.home_path = Some("/".to_string());
        user_info.desc = "System User".to_string();

        Ok(user_info)
    }

    /// 获取用户权限码 (迁移自 sUser.AccessCode，改为从 Casbin 获取)
    pub async fn get_access_codes(
        &self,
        user_id: i64,
        tenant_domain: &str,
        enforcer: &mut Enforcer,
    ) -> Result<AccessCodesResponse, ErrorCode> {
        // 从 Casbin 获取用户隐式权限（包含通过角色继承得到的权限）
        let permissions =
            enforcer.get_implicit_permissions_for_user(&user_id.to_string(), Some(tenant_domain));

        // 提取权限码：
        // - 兼容旧格式：resource（obj 字段）
        // - 扩展格式：resource::action（obj + act）
        let codes = build_access_codes_from_permissions(&permissions);

        Ok(AccessCodesResponse {
            codes,
            uid: user_id,
        })
    }

    /// 获取用户列表
    pub async fn list_users(
        &self,
        tenant_id: Uuid,
        query: &UserQuery,
    ) -> Result<(Vec<UserInfo>, i64), ErrorCode> {
        let page = query.page.unwrap_or(1).max(1) as u32;
        let page_size = query.page_size.unwrap_or(20).clamp(1, 100) as u32;

        let paged = self
            .repository
            .list(
                UserFilter {
                    tenant_id: Some(tenant_id),
                    username: None,
                    email: None,
                    search: query.search.clone(),
                    is_active: query.is_active,
                },
                Pagination { page, page_size },
            )
            .await
            .map_err(Self::map_repository_error)?;

        let users = paged.items.into_iter().map(Self::to_user_info).collect();
        Ok((users, paged.total))
    }

    /// 搜索用户（不强制租户过滤，用于联系人检索等场景）
    pub async fn search_users(
        &self,
        filter: UserFilter,
        pagination: Pagination,
    ) -> Result<(Vec<UserEntity>, i64), ErrorCode> {
        let paged = self
            .repository
            .list(filter, pagination)
            .await
            .map_err(Self::map_repository_error)?;

        Ok((paged.items, paged.total))
    }

    /// 更新用户
    pub async fn update_user(
        &self,
        user_id: i64,
        update: UpdateUser,
    ) -> Result<UserInfo, ErrorCode> {
        let user = self
            .repository
            .update(
                user_id,
                UpdateUserEntity {
                    email: update.email,
                    real_name: update.real_name,
                    avatar: update.avatar,
                    phone: update.phone,
                    is_active: update.is_active,
                    password_hash: None,
                },
            )
            .await
            .map_err(Self::map_repository_error)?;

        Ok(Self::to_user_info(user))
    }

    /// 软删除用户
    pub async fn delete_user(&self, user_id: i64) -> Result<(), ErrorCode> {
        self.repository
            .soft_delete(user_id)
            .await
            .map_err(Self::map_repository_error)?;

        Ok(())
    }
}

fn build_access_codes_from_permissions(permissions: &[Vec<String>]) -> Vec<String> {
    let mut code_set = HashSet::new();

    for permission in permissions {
        if permission.len() < 3 {
            continue;
        }

        let resource = permission[2].trim();
        if resource.is_empty() {
            continue;
        }
        code_set.insert(resource.to_string());

        if permission.len() >= 4 {
            let action = permission[3].trim();
            if !action.is_empty() {
                code_set.insert(format!("{resource}::{action}"));
            }
        }
    }

    let mut codes: Vec<String> = code_set.into_iter().collect();
    codes.sort();
    codes
}

#[cfg(test)]
mod tests {
    use super::build_access_codes_from_permissions;

    #[test]
    fn build_access_codes_returns_sorted_and_deduplicated_codes() {
        let permissions = vec![
            vec![
                "admin".to_string(),
                "default".to_string(),
                "/api/v1/admin/channels".to_string(),
                "read".to_string(),
            ],
            vec![
                "admin".to_string(),
                "default".to_string(),
                "/api/v1/admin/channels".to_string(),
                "write".to_string(),
            ],
            vec![
                "admin".to_string(),
                "default".to_string(),
                "/api/v1/admin/channels/**".to_string(),
                "manage".to_string(),
            ],
            vec![
                "admin".to_string(),
                "default".to_string(),
                "/api/v1/admin/channels".to_string(),
                "write".to_string(),
            ],
            vec![
                "admin".to_string(),
                "default".to_string(),
                "/api/v1/admin/channels".to_string(),
            ],
        ];

        let codes = build_access_codes_from_permissions(&permissions);

        assert_eq!(
            codes,
            vec![
                "/api/v1/admin/channels".to_string(),
                "/api/v1/admin/channels/**".to_string(),
                "/api/v1/admin/channels/**::manage".to_string(),
                "/api/v1/admin/channels::read".to_string(),
                "/api/v1/admin/channels::write".to_string(),
            ]
        );
    }

    #[test]
    fn build_access_codes_ignores_invalid_entries() {
        let permissions = vec![
            vec!["admin".to_string()],
            vec![
                "admin".to_string(),
                "default".to_string(),
                "   ".to_string(),
                "read".to_string(),
            ],
            vec![
                "admin".to_string(),
                "default".to_string(),
                "/api/v1/admin/reports".to_string(),
                "   ".to_string(),
            ],
        ];

        let codes = build_access_codes_from_permissions(&permissions);

        assert_eq!(codes, vec!["/api/v1/admin/reports".to_string()]);
    }
}
