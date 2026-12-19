#![allow(dead_code)]

//! 菜单服务模块 (迁移自 gf-vben logic/user/user.go:Menu 和 logic/router/)

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use casbin::{CoreApi, Enforcer};
use uuid::Uuid;

use crate::errors::ErrorCode;
use crate::models::{
    MenuTreeNode, NewRouter, Router, RouterListResponse, RouterQuery, UpdateRouter,
};
use crate::repository::{
    MenuEntity, MenuFilter, MenuRepository, NewMenuEntity, Pagination, RepositoryError,
    UpdateMenuEntity,
};

/// 菜单服务
#[derive(Clone)]
pub struct MenuService {
    repository: Arc<dyn MenuRepository>,
}

impl MenuService {
    pub fn new(repository: Arc<dyn MenuRepository>) -> Self {
        Self { repository }
    }

    fn map_repository_error(err: RepositoryError) -> ErrorCode {
        match err {
            RepositoryError::NotFound(_) => ErrorCode::MenuNotFound,
            RepositoryError::AlreadyExists(_) | RepositoryError::Validation(_) => {
                ErrorCode::InvalidParams
            }
            _ => ErrorCode::General,
        }
    }

    fn to_model(entity: MenuEntity) -> Router {
        Router {
            id: entity.id,
            tenant_id: entity.tenant_id,
            parent_id: entity.parent_id,
            path: entity.path,
            name: entity.name,
            component: entity.component,
            redirect: entity.redirect,
            title: entity.title,
            icon: entity.icon,
            order_no: entity.order_no,
            status: entity.status,
            hide_menu: entity.hide_menu,
            hide_breadcrumb: entity.hide_breadcrumb,
            hide_children_in_menu: entity.hide_children_in_menu,
            affix: entity.affix,
            frame_src: entity.frame_src,
            permission_code: entity.permission_code,
            created_at: entity.created_at,
            updated_at: entity.updated_at,
            deleted_at: entity.deleted_at,
        }
    }

    fn to_new_entity(new_menu: NewRouter) -> NewMenuEntity {
        NewMenuEntity {
            tenant_id: new_menu.tenant_id,
            parent_id: new_menu.parent_id,
            path: new_menu.path,
            name: new_menu.name,
            component: new_menu.component,
            redirect: new_menu.redirect,
            title: new_menu.title,
            icon: new_menu.icon,
            order_no: new_menu.order_no,
            status: new_menu.status,
            hide_menu: new_menu.hide_menu,
            hide_breadcrumb: new_menu.hide_breadcrumb,
            hide_children_in_menu: new_menu.hide_children_in_menu,
            affix: new_menu.affix,
            frame_src: new_menu.frame_src,
            permission_code: new_menu.permission_code,
        }
    }

    fn to_update_entity(update: UpdateRouter) -> UpdateMenuEntity {
        UpdateMenuEntity {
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
        }
    }

    /// 获取所有菜单 (迁移自 dao.Router.Ctx(ctx).Where(status, 1))
    pub async fn get_all_menus(&self, tenant_id: Option<Uuid>) -> Result<Vec<Router>, ErrorCode> {
        let mut menus = self
            .repository
            .find_by_tenant(tenant_id)
            .await
            .map_err(Self::map_repository_error)?;

        menus.sort_by(|a, b| a.order_no.cmp(&b.order_no).then(a.id.cmp(&b.id)));

        let menus = menus.into_iter().map(Self::to_model).collect();
        Ok(Self::without_retired_menus(menus))
    }

    /// Matches a retired console route or one of its slash-delimited children.
    pub(crate) fn is_retired_menu_path(path: &str) -> bool {
        include_str!("../../config/retired_im_menu_paths.txt")
            .lines()
            .any(|root| {
                path.strip_prefix(root)
                    .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('/'))
            })
    }

    /// Excludes retired rows and descendants from navigation and menu policy synchronization.
    fn without_retired_menus(mut menus: Vec<Router>) -> Vec<Router> {
        let full_paths = Self::resolve_menu_full_paths(&menus);
        let mut pending = Vec::new();
        let mut children_by_parent = HashMap::<i32, Vec<i32>>::new();
        for menu in &menus {
            children_by_parent
                .entry(menu.parent_id)
                .or_default()
                .push(menu.id);
            if full_paths
                .get(&menu.id)
                .is_some_and(|path| Self::is_retired_menu_path(path))
            {
                pending.push(menu.id);
            }
        }

        let mut retired = HashSet::new();
        while let Some(id) = pending.pop() {
            if retired.insert(id) {
                if let Some(children) = children_by_parent.remove(&id) {
                    pending.extend(children);
                }
            }
        }
        menus.retain(|menu| !retired.contains(&menu.id));
        tracing::debug!(
            retired = retired.len(),
            visible = menus.len(),
            "filtered navigation menus"
        );
        menus
    }

    /// 构建菜单树 (迁移自 menu.BuildRouter 来自 gf-utility)
    pub fn build_tree(menus: Vec<Router>) -> Vec<MenuTreeNode> {
        let mut children_map: HashMap<i32, Vec<Router>> = HashMap::new();
        let mut roots: Vec<Router> = Vec::new();

        for menu in menus {
            if menu.parent_id == 0 {
                roots.push(menu);
            } else {
                children_map.entry(menu.parent_id).or_default().push(menu);
            }
        }

        for children in children_map.values_mut() {
            children.sort_by(|a, b| a.order_no.cmp(&b.order_no).then(a.id.cmp(&b.id)));
        }

        fn build_node(router: &Router, children_map: &HashMap<i32, Vec<Router>>) -> MenuTreeNode {
            let mut node = MenuTreeNode::from_router(router);

            if let Some(children) = children_map.get(&router.id) {
                node.children = children
                    .iter()
                    .map(|child| build_node(child, children_map))
                    .collect();
            }

            node
        }

        roots.sort_by(|a, b| a.order_no.cmp(&b.order_no).then(a.id.cmp(&b.id)));

        roots
            .iter()
            .map(|router| build_node(router, &children_map))
            .collect()
    }

    /// Builds a console tree from permitted methods and their structural parents.
    pub(crate) fn build_console_tree(
        menus: Vec<Router>,
        buttons: &BTreeSet<String>,
    ) -> Vec<MenuTreeNode> {
        let visible = Self::without_retired_menus(menus)
            .into_iter()
            .filter(|menu| {
                menu.permission_code
                    .as_ref()
                    .is_none_or(|code| buttons.contains(code))
            })
            .collect();
        let mut tree = Self::build_tree(visible);
        Self::retain_console_branches(&mut tree);
        tree
    }

    /// Keeps a code-free container only when it leads to an accessible menu.
    fn retain_console_branches(nodes: &mut Vec<MenuTreeNode>) {
        for node in nodes.iter_mut() {
            Self::retain_console_branches(&mut node.children);
        }
        nodes.retain(|node| node.permission_code.is_some() || !node.children.is_empty());
    }

    /// Canonicalizes a menu route before navigation or Casbin compares it.
    pub(crate) fn normalize_menu_path(path: &str) -> String {
        let trimmed = path.trim();
        if trimmed.is_empty() || trimmed == "/" {
            return "/".to_string();
        }
        let with_leading = if trimmed.starts_with('/') {
            trimmed.to_string()
        } else {
            format!("/{}", trimmed)
        };
        let compact = with_leading
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect::<Vec<_>>()
            .join("/");
        format!("/{}", compact)
    }

    /// Resolves absolute navigation paths for persisted menus and relative child routes.
    pub(crate) fn resolve_menu_full_paths(menus: &[Router]) -> HashMap<i32, String> {
        let index: HashMap<i32, &Router> = menus.iter().map(|item| (item.id, item)).collect();
        let mut cache = HashMap::<i32, String>::new();

        fn resolve_node_path(
            menu_id: i32,
            index: &HashMap<i32, &Router>,
            cache: &mut HashMap<i32, String>,
            visiting: &mut HashSet<i32>,
        ) -> String {
            if let Some(path) = cache.get(&menu_id) {
                return path.clone();
            }

            let Some(current) = index.get(&menu_id) else {
                return "/".to_string();
            };

            if !visiting.insert(menu_id) {
                // 出现循环父子关系时，降级为当前路径，避免递归爆栈。
                let fallback = MenuService::normalize_menu_path(&current.path);
                cache.insert(menu_id, fallback.clone());
                return fallback;
            }

            let current_path = current.path.trim();
            let resolved = if current.parent_id == 0 || current_path.starts_with('/') {
                MenuService::normalize_menu_path(current_path)
            } else {
                let parent_path = resolve_node_path(current.parent_id, index, cache, visiting);
                if parent_path == "/" {
                    MenuService::normalize_menu_path(&format!("/{}", current_path))
                } else {
                    MenuService::normalize_menu_path(&format!("{}/{}", parent_path, current_path))
                }
            };

            visiting.remove(&menu_id);
            cache.insert(menu_id, resolved.clone());
            resolved
        }

        for menu in menus {
            let mut visiting = HashSet::new();
            let _ = resolve_node_path(menu.id, &index, &mut cache, &mut visiting);
        }

        cache
    }

    fn resolve_full_menu_path(parent_path: &str, current_path: &str) -> String {
        let current = current_path.trim();
        if current.is_empty() {
            return Self::normalize_menu_path(parent_path);
        }
        if current.starts_with('/') {
            return Self::normalize_menu_path(current);
        }

        let parent = Self::normalize_menu_path(parent_path);
        if parent == "/" {
            return Self::normalize_menu_path(&format!("/{}", current));
        }
        Self::normalize_menu_path(&format!("{}/{}", parent, current))
    }

    fn filter_nodes_by_permission(
        nodes: Vec<MenuTreeNode>,
        user_id: &str,
        tenant_domain: &str,
        enforcer: &Enforcer,
        parent_full_path: &str,
    ) -> Vec<MenuTreeNode> {
        let mut filtered = Vec::new();

        for mut node in nodes {
            let full_path = Self::resolve_full_menu_path(parent_full_path, &node.path);
            let children = Self::filter_nodes_by_permission(
                std::mem::take(&mut node.children),
                user_id,
                tenant_domain,
                enforcer,
                &full_path,
            );

            let has_permission = enforcer
                .enforce((user_id, tenant_domain, full_path.as_str(), "read"))
                .unwrap_or(false);

            if has_permission || !children.is_empty() {
                node.children = children;
                filtered.push(node);
            }
        }

        filtered
    }

    /// Casbin 权限过滤（按完整菜单路径过滤）
    pub fn filter_by_permission(
        &self,
        menus: Vec<MenuTreeNode>,
        subject: impl ToString,
        tenant_domain: &str,
        enforcer: &Enforcer,
    ) -> Vec<MenuTreeNode> {
        let user_id_str = subject.to_string();
        // 超级管理员（或具备全局删除权限的等效角色）直接返回全部菜单。
        // 使用探针资源避免管理员的 read/** 基线策略被误判为“全菜单”。
        let is_super_admin = enforcer
            .enforce((
                &user_id_str,
                tenant_domain,
                "/__menu_super_admin_probe__",
                "delete",
            ))
            .unwrap_or(false);
        if is_super_admin {
            return menus;
        }
        Self::filter_nodes_by_permission(menus, &user_id_str, tenant_domain, enforcer, "/")
    }

    /// 获取用户菜单树
    pub async fn get_user_menu_tree(
        &self,
        subject: impl ToString,
        tenant_id: Option<Uuid>,
        tenant_domain: &str,
        enforcer: &Enforcer,
    ) -> Result<Vec<MenuTreeNode>, ErrorCode> {
        let menus = self.get_all_menus(tenant_id).await?;
        let tree = Self::build_tree(menus);
        Ok(self.filter_by_permission(tree, subject, tenant_domain, enforcer))
    }

    /// 获取菜单列表 (管理接口)
    pub async fn list_menus(
        &self,
        tenant_id: Option<Uuid>,
        query: &RouterQuery,
    ) -> Result<(Vec<RouterListResponse>, i64), ErrorCode> {
        let page = query.page.unwrap_or(1).max(1) as u32;
        let page_size = query.page_size.unwrap_or(100).clamp(1, 500) as u32;

        let paged = self
            .repository
            .list(
                MenuFilter {
                    tenant_id,
                    parent_id: query.parent_id,
                    status: query.status,
                },
                Pagination { page, page_size },
            )
            .await
            .map_err(Self::map_repository_error)?;

        let responses = paged
            .items
            .into_iter()
            .map(Self::to_model)
            .map(RouterListResponse::from)
            .collect();

        Ok((responses, paged.total))
    }

    /// 创建菜单
    pub async fn create_menu(&self, new_menu: NewRouter) -> Result<i32, ErrorCode> {
        let created = self
            .repository
            .create(Self::to_new_entity(new_menu))
            .await
            .map_err(Self::map_repository_error)?;

        Ok(created.id)
    }

    /// 更新菜单
    pub async fn update_menu(&self, menu_id: i32, update: UpdateRouter) -> Result<(), ErrorCode> {
        self.repository
            .update(menu_id, Self::to_update_entity(update))
            .await
            .map_err(Self::map_repository_error)?;

        Ok(())
    }

    /// 删除菜单 (软删除)
    pub async fn delete_menu(&self, menu_id: i32) -> Result<(), ErrorCode> {
        if self
            .repository
            .find_by_id(menu_id)
            .await
            .map_err(Self::map_repository_error)?
            .is_none()
        {
            return Err(ErrorCode::MenuNotFound);
        }

        self.repository
            .soft_delete(menu_id)
            .await
            .map_err(Self::map_repository_error)?;

        Ok(())
    }

    /// 获取单个菜单
    pub async fn get_menu(&self, menu_id: i32) -> Result<Router, ErrorCode> {
        let menu = self
            .repository
            .find_by_id(menu_id)
            .await
            .map_err(Self::map_repository_error)?
            .ok_or(ErrorCode::MenuNotFound)?;

        Ok(Self::to_model(menu))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn create_test_router(
        id: i32,
        parent_id: i32,
        path: &str,
        title: &str,
        order_no: i32,
    ) -> Router {
        Router {
            id,
            tenant_id: None,
            parent_id,
            path: path.to_string(),
            name: path.replace("/", "_"),
            component: Some("LAYOUT".to_string()),
            redirect: None,
            title: title.to_string(),
            icon: None,
            order_no,
            status: 1,
            hide_menu: false,
            hide_breadcrumb: false,
            hide_children_in_menu: false,
            affix: false,
            frame_src: None,
            permission_code: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            deleted_at: None,
        }
    }

    #[test]
    fn test_build_tree() {
        let menus = vec![
            create_test_router(1, 0, "/dashboard", "仪表盘", 1),
            create_test_router(2, 1, "analysis", "分析页", 1),
            create_test_router(3, 1, "workbench", "工作台", 2),
            create_test_router(4, 0, "/system", "系统管理", 99),
            create_test_router(5, 4, "account", "账号管理", 1),
        ];

        let tree = MenuService::build_tree(menus);

        assert_eq!(tree.len(), 2);
        assert_eq!(tree[0].path, "/dashboard");
        assert_eq!(tree[0].children.len(), 2);
        assert_eq!(tree[1].path, "/system");
        assert_eq!(tree[1].children.len(), 1);
    }
}
