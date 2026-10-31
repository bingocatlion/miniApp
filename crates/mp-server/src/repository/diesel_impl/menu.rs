//! Diesel Menu Repository 实现

use async_trait::async_trait;
use chrono::Utc;
use diesel::prelude::*;
use uuid::Uuid;

use crate::db::DbPool;
use crate::models::{NewRouter, Router, UpdateRouter};
use crate::repository::{
    log_menu_repository_slow_operation, menu_repository_slow_query_threshold, MenuEntity,
    MenuFilter, MenuRepository, NewMenuEntity, PagedResult, Pagination, RepositoryError,
    UpdateMenuEntity,
};
use crate::schema::routers;

/// Diesel 菜单 Repository
pub struct DieselMenuRepository {
    pool: DbPool,
}

impl DieselMenuRepository {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_menu_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            menu_repository_slow_query_threshold(),
        );
        result
    }
}

#[async_trait]
impl MenuRepository for DieselMenuRepository {
    async fn find_by_id(&self, id: i32) -> Result<Option<MenuEntity>, RepositoryError> {
        self.observe_slow_query("menu_repository.diesel.find_by_id", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let menu = routers::table
                    .find(id)
                    .filter(routers::deleted_at.is_null())
                    .select(Router::as_select())
                    .first(&mut conn)
                    .optional()?;

                Ok(menu.map(MenuEntity::from))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn find_by_tenant(
        &self,
        tenant_id: Option<Uuid>,
    ) -> Result<Vec<MenuEntity>, RepositoryError> {
        self.observe_slow_query("menu_repository.diesel.find_by_tenant", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let menus: Vec<Router> = match tenant_id {
                    Some(tid) => {
                        let tenant_match = routers::tenant_id.eq(Some(tid));

                        routers::table
                            .filter(tenant_match.or(routers::tenant_id.is_null()))
                            .filter(routers::deleted_at.is_null())
                            .filter(routers::status.eq(1))
                            .order(routers::order_no.asc())
                            .select(Router::as_select())
                            .load(&mut conn)?
                    }
                    None => routers::table
                        .filter(routers::tenant_id.is_null())
                        .filter(routers::deleted_at.is_null())
                        .filter(routers::status.eq(1))
                        .order(routers::order_no.asc())
                        .select(Router::as_select())
                        .load(&mut conn)?,
                };

                Ok(menus.into_iter().map(MenuEntity::from).collect())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn find_children(&self, parent_id: i32) -> Result<Vec<MenuEntity>, RepositoryError> {
        self.observe_slow_query("menu_repository.diesel.find_children", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let children: Vec<Router> = routers::table
                    .filter(routers::parent_id.eq(parent_id))
                    .filter(routers::deleted_at.is_null())
                    .filter(routers::status.eq(1))
                    .order(routers::order_no.asc())
                    .select(Router::as_select())
                    .load(&mut conn)?;

                Ok(children.into_iter().map(MenuEntity::from).collect())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn create(&self, menu: NewMenuEntity) -> Result<MenuEntity, RepositoryError> {
        self.observe_slow_query("menu_repository.diesel.create", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let new_menu = NewRouter {
                    tenant_id: menu.tenant_id,
                    parent_id: menu.parent_id,
                    path: menu.path,
                    name: menu.name,
                    component: menu.component,
                    redirect: menu.redirect,
                    title: menu.title,
                    icon: menu.icon,
                    order_no: menu.order_no,
                    status: menu.status,
                    hide_menu: menu.hide_menu,
                    hide_breadcrumb: menu.hide_breadcrumb,
                    hide_children_in_menu: menu.hide_children_in_menu,
                    affix: menu.affix,
                    frame_src: menu.frame_src,
                    permission_code: menu.permission_code,
                };

                let created: Router = diesel::insert_into(routers::table)
                    .values(new_menu)
                    .returning(Router::as_returning())
                    .get_result(&mut conn)?;

                Ok(MenuEntity::from(created))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn update(
        &self,
        id: i32,
        update: UpdateMenuEntity,
    ) -> Result<MenuEntity, RepositoryError> {
        self.observe_slow_query("menu_repository.diesel.update", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let diesel_update = UpdateRouter {
                    parent_id: update.parent_id,
                    path: update.path,
                    name: update.name,
                    component: update.component,
                    redirect: update.redirect,
                    title: update.title,
                    icon: update.icon,
                    order_no: update.order_no,
                    status: update.status,
                    hide_menu: update.hide_menu,
                    hide_breadcrumb: update.hide_breadcrumb,
                    hide_children_in_menu: update.hide_children_in_menu,
                    affix: update.affix,
                    frame_src: update.frame_src,
                    permission_code: update.permission_code,
                    updated_at: Some(Utc::now()),
                };

                let updated: Router = diesel::update(routers::table.find(id))
                    .set(diesel_update)
                    .returning(Router::as_returning())
                    .get_result(&mut conn)?;

                Ok(MenuEntity::from(updated))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn soft_delete(&self, id: i32) -> Result<(), RepositoryError> {
        self.observe_slow_query("menu_repository.diesel.soft_delete", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                diesel::update(routers::table.find(id))
                    .set(routers::deleted_at.eq(Some(crate::db_types::as_db_time(Utc::now()))))
                    .execute(&mut conn)?;

                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn list(
        &self,
        filter: MenuFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<MenuEntity>, RepositoryError> {
        self.observe_slow_query("menu_repository.diesel.list", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let mut query = routers::table
                    .filter(routers::deleted_at.is_null())
                    .into_boxed();
                let mut count_query = routers::table
                    .filter(routers::deleted_at.is_null())
                    .into_boxed();

                if let Some(tenant_id) = filter.tenant_id {
                    let tenant_match = routers::tenant_id.eq(Some(tenant_id));

                    query = query.filter(tenant_match.or(routers::tenant_id.is_null()));

                    let count_tenant_match = routers::tenant_id.eq(Some(tenant_id));

                    count_query =
                        count_query.filter(count_tenant_match.or(routers::tenant_id.is_null()));
                }

                if let Some(parent_id) = filter.parent_id {
                    query = query.filter(routers::parent_id.eq(parent_id));
                    count_query = count_query.filter(routers::parent_id.eq(parent_id));
                }

                if let Some(status) = filter.status {
                    query = query.filter(routers::status.eq(status));
                    count_query = count_query.filter(routers::status.eq(status));
                }

                // Count total
                let total: i64 = count_query.count().get_result(&mut conn)?;

                // Get page
                let menus: Vec<Router> = query
                    .order(routers::order_no.asc())
                    .offset(pagination.offset() as i64)
                    .limit(pagination.page_size as i64)
                    .select(Router::as_select())
                    .load(&mut conn)?;

                let items: Vec<MenuEntity> = menus.into_iter().map(MenuEntity::from).collect();

                Ok(PagedResult::new(items, total, &pagination))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }
}
