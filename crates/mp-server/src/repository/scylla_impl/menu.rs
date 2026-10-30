//! ScyllaDB Menu Repository 实现

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use scylla::DeserializeRow;
use std::sync::Arc;
use uuid::Uuid;

use crate::repository::{
    log_menu_repository_slow_operation, menu_repository_slow_query_threshold, MenuEntity,
    MenuFilter, MenuRepository, NewMenuEntity, PagedResult, Pagination, RepositoryError,
    UpdateMenuEntity,
};

/// ScyllaDB 菜单 Repository
pub struct ScyllaMenuRepository {
    session: Arc<Session>,
}

#[derive(DeserializeRow)]
#[scylla(crate = "scylla")]
struct MenuRow {
    id: i32,
    tenant_id: Option<Uuid>,
    parent_id: i32,
    path: String,
    name: String,
    component: Option<String>,
    redirect: Option<String>,
    title: String,
    icon: Option<String>,
    order_no: i32,
    status: i32,
    hide_menu: bool,
    hide_breadcrumb: bool,
    hide_children_in_menu: bool,
    affix: bool,
    frame_src: Option<String>,
    permission_code: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    deleted_at: Option<DateTime<Utc>>,
}

impl ScyllaMenuRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_menu_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            menu_repository_slow_query_threshold(),
        );
        result
    }

    fn row_to_entity(row: MenuRow) -> Option<MenuEntity> {
        if row.deleted_at.is_some() {
            return None;
        }

        Some(MenuEntity {
            id: row.id,
            tenant_id: row.tenant_id,
            parent_id: row.parent_id,
            path: row.path,
            name: row.name,
            component: row.component,
            redirect: row.redirect,
            title: row.title,
            icon: row.icon,
            order_no: row.order_no,
            status: row.status,
            hide_menu: row.hide_menu,
            hide_breadcrumb: row.hide_breadcrumb,
            hide_children_in_menu: row.hide_children_in_menu,
            affix: row.affix,
            frame_src: row.frame_src,
            permission_code: row.permission_code,
            created_at: row.created_at,
            updated_at: row.updated_at,
            deleted_at: row.deleted_at,
        })
    }

    fn matches_tenant(entity: &MenuEntity, tenant_id: Option<Uuid>) -> bool {
        match tenant_id {
            Some(tid) => entity.tenant_id == Some(tid) || entity.tenant_id.is_none(),
            None => entity.tenant_id.is_none(),
        }
    }

    fn to_sorted(mut items: Vec<MenuEntity>) -> Vec<MenuEntity> {
        items.sort_by(|a, b| a.order_no.cmp(&b.order_no).then(a.id.cmp(&b.id)));
        items
    }

    async fn load_all_menus(&self) -> Result<Vec<MenuEntity>, RepositoryError> {
        let query = r#"
            SELECT id, tenant_id, parent_id, path, name, component, redirect, title, icon,
                   order_no, status, hide_menu, hide_breadcrumb, hide_children_in_menu,
                   affix, frame_src, permission_code, created_at, updated_at, deleted_at
            FROM menus ALLOW FILTERING
        "#;

        let result = self
            .session
            .query_unpaged(query, &[])
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let mut items = Vec::new();
        let rows_result = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        for row in rows_result
            .rows::<MenuRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
            if let Some(entity) = Self::row_to_entity(row) {
                items.push(entity);
            }
        }

        Ok(items)
    }
}

#[async_trait]
impl MenuRepository for ScyllaMenuRepository {
    async fn find_by_id(&self, id: i32) -> Result<Option<MenuEntity>, RepositoryError> {
        self.observe_slow_query("menu_repository.scylladb.find_by_id", async move {
            let query = r#"
                SELECT id, tenant_id, parent_id, path, name, component, redirect, title, icon,
                       order_no, status, hide_menu, hide_breadcrumb, hide_children_in_menu,
                       affix, frame_src, permission_code, created_at, updated_at, deleted_at
                FROM menus WHERE id = ? ALLOW FILTERING
            "#;

            let result = self
                .session
                .query_unpaged(query, (id,))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows_result = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            if let Some(row) = rows_result
                .maybe_first_row::<MenuRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                return Ok(Self::row_to_entity(row));
            }

            Ok(None)
        })
        .await
    }

    async fn find_by_tenant(
        &self,
        tenant_id: Option<Uuid>,
    ) -> Result<Vec<MenuEntity>, RepositoryError> {
        self.observe_slow_query("menu_repository.scylladb.find_by_tenant", async move {
            let items = self
                .load_all_menus()
                .await?
                .into_iter()
                .filter(|entity| entity.status == 1)
                .filter(|entity| Self::matches_tenant(entity, tenant_id))
                .collect::<Vec<_>>();

            Ok(Self::to_sorted(items))
        })
        .await
    }

    async fn find_children(&self, parent_id: i32) -> Result<Vec<MenuEntity>, RepositoryError> {
        self.observe_slow_query("menu_repository.scylladb.find_children", async move {
            let items = self
                .load_all_menus()
                .await?
                .into_iter()
                .filter(|entity| entity.status == 1)
                .filter(|entity| entity.parent_id == parent_id)
                .collect::<Vec<_>>();

            Ok(Self::to_sorted(items))
        })
        .await
    }

    async fn create(&self, menu: NewMenuEntity) -> Result<MenuEntity, RepositoryError> {
        self.observe_slow_query("menu_repository.scylladb.create", async move {
            let now = Utc::now();

        // Generate ID (in production, use a proper ID generator)
        let id = (now.timestamp_millis() % i32::MAX as i64) as i32;

        // Split insert into two queries to stay under 16 parameter limit
        // First insert: basic fields (13 params)
        let query1 = r#"
            INSERT INTO menus (id, tenant_id, parent_id, path, name, component, redirect, title, icon,
                              order_no, status, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        "#;

            self.session
                .query_unpaged(
                    query1,
                    (
                        id,
                        menu.tenant_id,
                        menu.parent_id,
                        &menu.path,
                        &menu.name,
                        &menu.component,
                        &menu.redirect,
                        &menu.title,
                        &menu.icon,
                        menu.order_no,
                        menu.status,
                        now,
                        now,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

        // Second update: boolean and optional fields (9 params)
        let query2 = r#"
            UPDATE menus SET hide_menu = ?, hide_breadcrumb = ?, hide_children_in_menu = ?,
                            affix = ?, frame_src = ?, permission_code = ?
            WHERE tenant_id = ? AND id = ?
        "#;

            self.session
                .query_unpaged(
                    query2,
                    (
                        menu.hide_menu,
                        menu.hide_breadcrumb,
                        menu.hide_children_in_menu,
                        menu.affix,
                        &menu.frame_src,
                        &menu.permission_code,
                        menu.tenant_id,
                        id,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(MenuEntity {
                id,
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
                created_at: now,
                updated_at: now,
                deleted_at: None,
            })
        })
        .await
    }

    async fn update(
        &self,
        id: i32,
        update: UpdateMenuEntity,
    ) -> Result<MenuEntity, RepositoryError> {
        self.observe_slow_query("menu_repository.scylladb.update", async move {
            let existing = self
                .find_by_id(id)
                .await?
                .ok_or_else(|| RepositoryError::NotFound("Menu not found".to_string()))?;

            let now = Utc::now();

            let new_menu = MenuEntity {
                id,
                tenant_id: existing.tenant_id,
                parent_id: update.parent_id.unwrap_or(existing.parent_id),
                path: update.path.unwrap_or(existing.path),
                name: update.name.unwrap_or(existing.name),
                component: update.component.or(existing.component),
                redirect: update.redirect.or(existing.redirect),
                title: update.title.unwrap_or(existing.title),
                icon: update.icon.or(existing.icon),
                order_no: update.order_no.unwrap_or(existing.order_no),
                status: update.status.unwrap_or(existing.status),
                hide_menu: update.hide_menu.unwrap_or(existing.hide_menu),
                hide_breadcrumb: update.hide_breadcrumb.unwrap_or(existing.hide_breadcrumb),
                hide_children_in_menu: update
                    .hide_children_in_menu
                    .unwrap_or(existing.hide_children_in_menu),
                affix: update.affix.unwrap_or(existing.affix),
                frame_src: update.frame_src.or(existing.frame_src),
                permission_code: update.permission_code.or(existing.permission_code),
                created_at: existing.created_at,
                updated_at: now,
                deleted_at: None,
            };

            // Split update into two queries to stay under 16 parameter limit
            // First update: basic fields (11 params)
            let query1 = r#"
            UPDATE menus SET parent_id = ?, path = ?, name = ?, component = ?, redirect = ?,
                            title = ?, icon = ?, order_no = ?, status = ?, updated_at = ?
            WHERE tenant_id = ? AND id = ?
        "#;

            self.session
                .query_unpaged(
                    query1,
                    (
                        new_menu.parent_id,
                        &new_menu.path,
                        &new_menu.name,
                        &new_menu.component,
                        &new_menu.redirect,
                        &new_menu.title,
                        &new_menu.icon,
                        new_menu.order_no,
                        new_menu.status,
                        now,
                        existing.tenant_id,
                        id,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            // Second update: boolean fields (7 params)
            let query2 = r#"
            UPDATE menus SET hide_menu = ?, hide_breadcrumb = ?, hide_children_in_menu = ?,
                            affix = ?, frame_src = ?, permission_code = ?
            WHERE tenant_id = ? AND id = ?
        "#;

            self.session
                .query_unpaged(
                    query2,
                    (
                        new_menu.hide_menu,
                        new_menu.hide_breadcrumb,
                        new_menu.hide_children_in_menu,
                        new_menu.affix,
                        &new_menu.frame_src,
                        &new_menu.permission_code,
                        existing.tenant_id,
                        id,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(new_menu)
        })
        .await
    }

    async fn soft_delete(&self, id: i32) -> Result<(), RepositoryError> {
        self.observe_slow_query("menu_repository.scylladb.soft_delete", async move {
            let existing = self
                .find_by_id(id)
                .await?
                .ok_or_else(|| RepositoryError::NotFound("Menu not found".to_string()))?;

            let now = Utc::now();

            let query = "UPDATE menus SET deleted_at = ? WHERE tenant_id = ? AND id = ?";

            self.session
                .query_unpaged(query, (now, existing.tenant_id, id))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(())
        })
        .await
    }

    async fn list(
        &self,
        filter: MenuFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<MenuEntity>, RepositoryError> {
        self.observe_slow_query("menu_repository.scylladb.list", async move {
            let items = self
                .load_all_menus()
                .await?
                .into_iter()
                .filter(|entity| {
                    filter
                        .tenant_id
                        .map(|tid| Self::matches_tenant(entity, Some(tid)))
                        .unwrap_or(true)
                })
                .filter(|entity| {
                    filter
                        .parent_id
                        .map(|parent_id| entity.parent_id == parent_id)
                        .unwrap_or(true)
                })
                .filter(|entity| {
                    filter
                        .status
                        .map(|status| entity.status == status)
                        .unwrap_or(true)
                })
                .collect::<Vec<_>>();

            let sorted = Self::to_sorted(items);
            let total = sorted.len() as i64;
            let offset = pagination.offset() as usize;
            let paged_items = if offset < sorted.len() {
                sorted
                    .into_iter()
                    .skip(offset)
                    .take(pagination.page_size as usize)
                    .collect()
            } else {
                Vec::new()
            };

            Ok(PagedResult::new(paged_items, total, &pagination))
        })
        .await
    }
}
