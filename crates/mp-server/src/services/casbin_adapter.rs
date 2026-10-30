#![allow(dead_code)]

//! Casbin 数据库适配器
//!
//! 实现 casbin::Adapter trait，从数据库加载/保存策略，替代文件存储。
//! 支持动态策略更新和多租户隔离。

use async_trait::async_trait;
use casbin::{Filter, Model};
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::repository::{CasbinRepository, CasbinRule, RepositoryError};

/// 数据库适配器错误
#[derive(Debug)]
pub struct AdapterError(String);

impl std::fmt::Display for AdapterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CasbinAdapterError: {}", self.0)
    }
}

impl std::error::Error for AdapterError {}

impl From<RepositoryError> for AdapterError {
    fn from(e: RepositoryError) -> Self {
        AdapterError(format!("{:?}", e))
    }
}

/// Casbin 数据库适配器
///
/// 使用 Repository pattern 实现策略的数据库持久化。
/// 适配所有实现 `CasbinRepository` 的后端。
pub struct DatabaseAdapter<R: CasbinRepository + 'static> {
    repository: Arc<R>,
    is_filtered: RwLock<bool>,
}

impl<R: CasbinRepository + 'static> DatabaseAdapter<R> {
    /// 创建新的数据库适配器
    pub fn new(repository: Arc<R>) -> Self {
        Self {
            repository,
            is_filtered: RwLock::new(false),
        }
    }
}

/// 将策略规则加载到 Casbin Model
fn load_policy_line(model: &mut dyn Model, ptype: &str, rule: Vec<String>) {
    let sec = match ptype.chars().next() {
        Some('p') => "p",
        Some('g') => "g",
        _ => return,
    };

    if let Some(assertion) = model.get_mut_model().get_mut(sec) {
        if let Some(ast) = assertion.get_mut(ptype) {
            // Casbin 2.0.9 使用 LinkedHashSet，使用 insert 方法
            ast.policy.insert(rule);
        }
    }
}

/// 将 CasbinRule 转换为 Vec<String>
fn casbin_rule_to_vec(rule: &CasbinRule) -> Vec<String> {
    let mut result = vec![rule.v0.clone()];

    if !rule.v1.is_empty() {
        result.push(rule.v1.clone());
    }
    if !rule.v2.is_empty() {
        result.push(rule.v2.clone());
    }
    if !rule.v3.is_empty() {
        result.push(rule.v3.clone());
    }
    if !rule.v4.is_empty() {
        result.push(rule.v4.clone());
    }
    if !rule.v5.is_empty() {
        result.push(rule.v5.clone());
    }

    result
}

/// 将 Vec<String> 转换为 CasbinRule
fn vec_to_casbin_rule(ptype: &str, rule: &[String]) -> CasbinRule {
    CasbinRule {
        ptype: ptype.to_string(),
        v0: rule.first().cloned().unwrap_or_default(),
        v1: rule.get(1).cloned().unwrap_or_default(),
        v2: rule.get(2).cloned().unwrap_or_default(),
        v3: rule.get(3).cloned().unwrap_or_default(),
        v4: rule.get(4).cloned().unwrap_or_default(),
        v5: rule.get(5).cloned().unwrap_or_default(),
    }
}

#[async_trait]
impl<R: CasbinRepository + 'static> casbin::Adapter for DatabaseAdapter<R> {
    /// 从数据库加载所有策略
    async fn load_policy(&self, model: &mut dyn Model) -> casbin::Result<()> {
        *self.is_filtered.write().await = false;

        let rules = self
            .repository
            .load_policies()
            .await
            .map_err(|e| casbin::error::AdapterError(Box::new(AdapterError(e.to_string()))))?;

        for rule in rules {
            let ptype = rule.ptype.clone();
            let values = casbin_rule_to_vec(&rule);
            load_policy_line(model, &ptype, values);
        }

        Ok(())
    }

    /// 加载过滤后的策略
    async fn load_filtered_policy<'a>(
        &mut self,
        model: &mut dyn Model,
        filter: Filter<'a>,
    ) -> casbin::Result<()> {
        let rules = self
            .repository
            .load_policies()
            .await
            .map_err(|e| casbin::error::AdapterError(Box::new(AdapterError(e.to_string()))))?;

        for rule in rules {
            let ptype = rule.ptype.clone();
            let values = casbin_rule_to_vec(&rule);

            // 应用过滤器
            let should_include =
                if ptype.starts_with('p') {
                    filter.p.is_empty()
                        || filter.p.iter().enumerate().all(|(i, f)| {
                            f.is_empty() || values.get(i).map(|v| v.as_str()) == Some(*f)
                        })
                } else if ptype.starts_with('g') {
                    filter.g.is_empty()
                        || filter.g.iter().enumerate().all(|(i, f)| {
                            f.is_empty() || values.get(i).map(|v| v.as_str()) == Some(*f)
                        })
                } else {
                    true
                };

            if should_include {
                load_policy_line(model, &ptype, values);
            }
        }

        *self.is_filtered.write().await = true;
        Ok(())
    }

    /// 保存所有策略到数据库
    async fn save_policy(&mut self, model: &mut dyn Model) -> casbin::Result<()> {
        // 先清除所有现有策略
        self.clear_policy().await?;

        // 保存 p 类型策略
        if let Some(p_assertions) = model.get_mut_model().get("p") {
            for (ptype, ast) in p_assertions.iter() {
                for rule in &ast.policy {
                    let casbin_rule = vec_to_casbin_rule(ptype, rule);
                    self.repository
                        .save_policy(casbin_rule)
                        .await
                        .map_err(|e| {
                            casbin::error::AdapterError(Box::new(AdapterError(e.to_string())))
                        })?;
                }
            }
        }

        // 保存 g 类型策略 (角色分配)
        if let Some(g_assertions) = model.get_mut_model().get("g") {
            for (ptype, ast) in g_assertions.iter() {
                for rule in &ast.policy {
                    let casbin_rule = vec_to_casbin_rule(ptype, rule);
                    self.repository
                        .save_policy(casbin_rule)
                        .await
                        .map_err(|e| {
                            casbin::error::AdapterError(Box::new(AdapterError(e.to_string())))
                        })?;
                }
            }
        }

        Ok(())
    }

    /// 清除数据库中的所有策略
    async fn clear_policy(&mut self) -> casbin::Result<()> {
        self.repository
            .clear_policies()
            .await
            .map_err(|e| casbin::error::AdapterError(Box::new(AdapterError(e.to_string()))))?;
        Ok(())
    }

    /// 是否使用了过滤器
    fn is_filtered(&self) -> bool {
        self.is_filtered
            .try_read()
            .map(|guard| *guard)
            .unwrap_or(false)
    }

    /// 添加单条策略
    async fn add_policy(
        &mut self,
        _sec: &str,
        ptype: &str,
        rule: Vec<String>,
    ) -> casbin::Result<bool> {
        let casbin_rule = vec_to_casbin_rule(ptype, &rule);
        self.repository
            .save_policy(casbin_rule)
            .await
            .map_err(|e| casbin::error::AdapterError(Box::new(AdapterError(e.to_string()))))?;
        Ok(true)
    }

    /// 批量添加策略
    async fn add_policies(
        &mut self,
        _sec: &str,
        ptype: &str,
        rules: Vec<Vec<String>>,
    ) -> casbin::Result<bool> {
        let casbin_rules: Vec<CasbinRule> = rules
            .iter()
            .map(|rule| vec_to_casbin_rule(ptype, rule))
            .collect();

        self.repository
            .save_policies(casbin_rules)
            .await
            .map_err(|e| casbin::error::AdapterError(Box::new(AdapterError(e.to_string()))))?;
        Ok(true)
    }

    /// 删除单条策略
    async fn remove_policy(
        &mut self,
        _sec: &str,
        ptype: &str,
        rule: Vec<String>,
    ) -> casbin::Result<bool> {
        let casbin_rule = vec_to_casbin_rule(ptype, &rule);
        self.repository
            .remove_policy(casbin_rule)
            .await
            .map_err(|e| casbin::error::AdapterError(Box::new(AdapterError(e.to_string()))))?;
        Ok(true)
    }

    /// 批量删除策略
    async fn remove_policies(
        &mut self,
        _sec: &str,
        ptype: &str,
        rules: Vec<Vec<String>>,
    ) -> casbin::Result<bool> {
        let casbin_rules: Vec<CasbinRule> = rules
            .iter()
            .map(|rule| vec_to_casbin_rule(ptype, rule))
            .collect();

        self.repository
            .remove_policies(casbin_rules)
            .await
            .map_err(|e| casbin::error::AdapterError(Box::new(AdapterError(e.to_string()))))?;
        Ok(true)
    }

    /// 根据条件删除策略
    async fn remove_filtered_policy(
        &mut self,
        _sec: &str,
        ptype: &str,
        field_index: usize,
        field_values: Vec<String>,
    ) -> casbin::Result<bool> {
        self.repository
            .remove_filtered_policies(ptype, field_index, field_values)
            .await
            .map_err(|e| casbin::error::AdapterError(Box::new(AdapterError(e.to_string()))))?;
        Ok(true)
    }
}

#[cfg(feature = "diesel-backend")]
pub mod diesel_adapter {
    use super::*;
    use crate::db::DbPool;
    use crate::repository::diesel_impl::DieselCasbinRepository;

    /// 创建 Diesel 数据库适配器
    pub fn create_diesel_adapter(pool: DbPool) -> DatabaseAdapter<DieselCasbinRepository> {
        let repository = Arc::new(DieselCasbinRepository::new(pool));
        DatabaseAdapter::new(repository)
    }
}

#[cfg(feature = "scylla-backend")]
pub mod scylla_adapter {
    use super::*;
    use crate::repository::scylla_impl::ScyllaCasbinRepository;
    use scylla::client::session::Session;

    /// 创建 ScyllaDB 数据库适配器
    pub fn create_scylla_adapter(session: Arc<Session>) -> DatabaseAdapter<ScyllaCasbinRepository> {
        let repository = Arc::new(ScyllaCasbinRepository::new(session));
        DatabaseAdapter::new(repository)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vec_to_casbin_rule() {
        let rule = vec![
            "admin".to_string(),
            "default".to_string(),
            "/api/users/*".to_string(),
            "read".to_string(),
        ];

        let casbin_rule = vec_to_casbin_rule("p", &rule);

        assert_eq!(casbin_rule.ptype, "p");
        assert_eq!(casbin_rule.v0, "admin");
        assert_eq!(casbin_rule.v1, "default");
        assert_eq!(casbin_rule.v2, "/api/users/*");
        assert_eq!(casbin_rule.v3, "read");
        assert_eq!(casbin_rule.v4, "");
        assert_eq!(casbin_rule.v5, "");
    }

    #[test]
    fn test_casbin_rule_to_vec() {
        let rule = CasbinRule {
            ptype: "g".to_string(),
            v0: "user-123".to_string(),
            v1: "admin".to_string(),
            v2: "default".to_string(),
            v3: String::new(),
            v4: String::new(),
            v5: String::new(),
        };

        let vec = casbin_rule_to_vec(&rule);

        assert_eq!(vec, vec!["user-123", "admin", "default"]);
    }
}
