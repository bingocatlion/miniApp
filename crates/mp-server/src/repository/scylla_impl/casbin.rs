//! ScyllaDB Casbin Repository 实现

use async_trait::async_trait;
use scylla::client::session::Session;
use std::sync::Arc;
use uuid::Uuid;

use crate::repository::{
    casbin_dedup_sorted_rules, casbin_dedup_sorted_strings, casbin_domain_candidates,
    casbin_non_empty_filtered_fields, casbin_repository_slow_query_threshold,
    casbin_rule_matches_filter, casbin_rule_matches_filtered_policy,
    log_casbin_repository_slow_operation, CasbinFilter, CasbinRepository, CasbinRule,
    RepositoryError,
};

/// ScyllaDB Casbin Repository
pub struct ScyllaCasbinRepository {
    session: Arc<Session>,
}

impl ScyllaCasbinRepository {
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
        log_casbin_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            casbin_repository_slow_query_threshold(),
        );
        result
    }
}

type RoleRow = (String,);
type PolicyRow = (String, String, String, String, String, String, String);

#[async_trait]
impl CasbinRepository for ScyllaCasbinRepository {
    async fn get_roles_for_user(
        &self,
        user_id: &str,
        domain: &str,
    ) -> Result<Vec<String>, RepositoryError> {
        self.observe_slow_query(
            "casbin_repository.scylladb.get_roles_for_user",
            async move {
                let query = "SELECT v1 FROM casbin_rule WHERE ptype = 'g' AND v0 = ? AND v2 = ? ALLOW FILTERING";
                let mut roles = Vec::new();

                for domain_candidate in casbin_domain_candidates(domain) {
                    let result = self
                        .session
                        .query_unpaged(query, (user_id, domain_candidate.as_str()))
                        .await
                        .map_err(|e| RepositoryError::Query(e.to_string()))?;

                    let rows_result = result
                        .into_rows_result()
                        .map_err(|e| RepositoryError::Query(e.to_string()))?;

                    for row in rows_result
                        .rows::<RoleRow>()
                        .map_err(|e| RepositoryError::Query(e.to_string()))?
                    {
                        let (role,) = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                        roles.push(role);
                    }
                }

                Ok(casbin_dedup_sorted_strings(roles))
            }
        )
        .await
    }

    async fn add_role_for_user(
        &self,
        user_id: &str,
        role: &str,
        domain: &str,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query("casbin_repository.scylladb.add_role_for_user", async move {
            let role_rule = CasbinRule::new_role_assignment(user_id, role, domain);
            if self.has_policy(&role_rule).await? {
                return Ok(());
            }

            let id = Uuid::new_v4();

            let query = r#"
            INSERT INTO casbin_rule (id, ptype, v0, v1, v2, v3, v4, v5)
            VALUES (?, 'g', ?, ?, ?, '', '', '')
        "#;

            self.session
                .query_unpaged(query, (id, user_id, role, domain))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(())
        })
        .await
    }

    async fn remove_role_for_user(
        &self,
        user_id: &str,
        role: &str,
        domain: &str,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "casbin_repository.scylladb.remove_role_for_user",
            async move {
                // 先查找匹配的记录 ID
                let query = "SELECT id FROM casbin_rule WHERE ptype = 'g' AND v0 = ? AND v1 = ? AND v2 = ? ALLOW FILTERING";

                let result = self
                    .session
                    .query_unpaged(query, (user_id, role, domain))
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;

                let rows_result = result
                    .into_rows_result()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;

                for row in rows_result
                    .rows::<(Uuid,)>()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?
                {
                    let (id,) = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                    let delete_query = "DELETE FROM casbin_rule WHERE id = ?";
                    self.session
                        .query_unpaged(delete_query, (id,))
                        .await
                        .map_err(|e| RepositoryError::Query(e.to_string()))?;
                }

                Ok(())
            },
        )
        .await
    }

    async fn load_policies(&self) -> Result<Vec<CasbinRule>, RepositoryError> {
        self.observe_slow_query("casbin_repository.scylladb.load_policies", async move {
            let query = "SELECT ptype, v0, v1, v2, v3, v4, v5 FROM casbin_rule";

            let result = self
                .session
                .query_unpaged(query, &[])
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let mut rules = Vec::new();

            let rows_result = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            for row in rows_result
                .rows::<PolicyRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                let (ptype, v0, v1, v2, v3, v4, v5) =
                    row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                rules.push(CasbinRule {
                    ptype,
                    v0,
                    v1,
                    v2,
                    v3,
                    v4,
                    v5,
                });
            }

            Ok(casbin_dedup_sorted_rules(rules))
        })
        .await
    }

    async fn save_policy(&self, rule: CasbinRule) -> Result<(), RepositoryError> {
        self.observe_slow_query("casbin_repository.scylladb.save_policy", async move {
            if self.has_policy(&rule).await? {
                return Ok(());
            }

            let id = Uuid::new_v4();

            let query = r#"
            INSERT INTO casbin_rule (id, ptype, v0, v1, v2, v3, v4, v5)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?)
        "#;

            self.session
                .query_unpaged(
                    query,
                    (
                        id,
                        &rule.ptype,
                        &rule.v0,
                        &rule.v1,
                        &rule.v2,
                        &rule.v3,
                        &rule.v4,
                        &rule.v5,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(())
        })
        .await
    }

    async fn save_policies(&self, rules: Vec<CasbinRule>) -> Result<(), RepositoryError> {
        self.observe_slow_query("casbin_repository.scylladb.save_policies", async move {
            for rule in rules {
                self.save_policy(rule).await?;
            }
            Ok(())
        })
        .await
    }

    async fn remove_policy(&self, rule: CasbinRule) -> Result<(), RepositoryError> {
        self.observe_slow_query("casbin_repository.scylladb.remove_policy", async move {
            // 先查找匹配的记录 ID
            let query = "SELECT id FROM casbin_rule WHERE ptype = ? AND v0 = ? AND v1 = ? AND v2 = ? AND v3 = ? AND v4 = ? AND v5 = ? ALLOW FILTERING";

            let result = self
                .session
                .query_unpaged(
                    query,
                    (
                        &rule.ptype,
                        &rule.v0,
                        &rule.v1,
                        &rule.v2,
                        &rule.v3,
                        &rule.v4,
                        &rule.v5,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows_result = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            for row in rows_result
                .rows::<(Uuid,)>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                let (id,) = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                let delete_query = "DELETE FROM casbin_rule WHERE id = ?";
                self.session
                    .query_unpaged(delete_query, (id,))
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
            }

            Ok(())
        })
        .await
    }

    async fn remove_policies(&self, rules: Vec<CasbinRule>) -> Result<(), RepositoryError> {
        self.observe_slow_query("casbin_repository.scylladb.remove_policies", async move {
            for rule in rules {
                self.remove_policy(rule).await?;
            }
            Ok(())
        })
        .await
    }

    async fn clear_policies(&self) -> Result<(), RepositoryError> {
        self.observe_slow_query("casbin_repository.scylladb.clear_policies", async move {
            let query = "TRUNCATE casbin_rule";

            self.session
                .query_unpaged(query, &[])
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(())
        })
        .await
    }

    async fn remove_filtered_policies(
        &self,
        ptype: &str,
        field_index: usize,
        field_values: Vec<String>,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query(
            "casbin_repository.scylladb.remove_filtered_policies",
            async move {
                casbin_non_empty_filtered_fields(field_index, &field_values)?;

                let policies = self.load_policies().await?;

                for policy in policies {
                    if casbin_rule_matches_filtered_policy(
                        &policy,
                        ptype,
                        field_index,
                        &field_values,
                    )? {
                        self.remove_policy(policy).await?;
                    }
                }

                Ok(())
            },
        )
        .await
    }

    async fn find_policies(
        &self,
        filter: CasbinFilter,
    ) -> Result<Vec<CasbinRule>, RepositoryError> {
        self.observe_slow_query("casbin_repository.scylladb.find_policies", async move {
            let policies = self.load_policies().await?;

            Ok(casbin_dedup_sorted_rules(
                policies
                    .into_iter()
                    .filter(|policy| casbin_rule_matches_filter(policy, &filter))
                    .collect(),
            ))
        })
        .await
    }

    async fn get_roles_in_domain(&self, domain: &str) -> Result<Vec<String>, RepositoryError> {
        self.observe_slow_query(
            "casbin_repository.scylladb.get_roles_in_domain",
            async move {
                let query =
                    "SELECT v0 FROM casbin_rule WHERE ptype = 'p' AND v1 = ? ALLOW FILTERING";
                let mut roles = Vec::new();

                for domain_candidate in casbin_domain_candidates(domain) {
                    let result = self
                        .session
                        .query_unpaged(query, (domain_candidate.as_str(),))
                        .await
                        .map_err(|e| RepositoryError::Query(e.to_string()))?;

                    let rows_result = result
                        .into_rows_result()
                        .map_err(|e| RepositoryError::Query(e.to_string()))?;

                    for row in rows_result
                        .rows::<(String,)>()
                        .map_err(|e| RepositoryError::Query(e.to_string()))?
                    {
                        let (role,) = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                        roles.push(role);
                    }
                }

                Ok(casbin_dedup_sorted_strings(roles))
            },
        )
        .await
    }

    async fn get_users_for_role(
        &self,
        role: &str,
        domain: &str,
    ) -> Result<Vec<String>, RepositoryError> {
        self.observe_slow_query(
            "casbin_repository.scylladb.get_users_for_role",
            async move {
                let query = "SELECT v0 FROM casbin_rule WHERE ptype = 'g' AND v1 = ? AND v2 = ? ALLOW FILTERING";
                let mut users = Vec::new();

                for domain_candidate in casbin_domain_candidates(domain) {
                    let result = self
                        .session
                        .query_unpaged(query, (role, domain_candidate.as_str()))
                        .await
                        .map_err(|e| RepositoryError::Query(e.to_string()))?;

                    let rows_result = result
                        .into_rows_result()
                        .map_err(|e| RepositoryError::Query(e.to_string()))?;

                    for row in rows_result
                        .rows::<(String,)>()
                        .map_err(|e| RepositoryError::Query(e.to_string()))?
                    {
                        let (user,) = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                        users.push(user);
                    }
                }

                Ok(casbin_dedup_sorted_strings(users))
            }
        )
        .await
    }

    async fn has_policy(&self, rule: &CasbinRule) -> Result<bool, RepositoryError> {
        self.observe_slow_query("casbin_repository.scylladb.has_policy", async move {
            let query = "SELECT COUNT(*) FROM casbin_rule WHERE ptype = ? AND v0 = ? AND v1 = ? AND v2 = ? AND v3 = ? AND v4 = ? AND v5 = ? ALLOW FILTERING";

            let result = self
                .session
                .query_unpaged(
                    query,
                    (
                        &rule.ptype,
                        &rule.v0,
                        &rule.v1,
                        &rule.v2,
                        &rule.v3,
                        &rule.v4,
                        &rule.v5,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows_result = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            if let Some(row) = rows_result
                .rows::<(i64,)>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?.next()
            {
                let (count,) = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                return Ok(count > 0);
            }

            Ok(false)
        })
        .await
    }

    async fn get_policies_for_role(
        &self,
        role: &str,
        domain: &str,
    ) -> Result<Vec<CasbinRule>, RepositoryError> {
        self.observe_slow_query(
            "casbin_repository.scylladb.get_policies_for_role",
            async move {
                let query = "SELECT ptype, v0, v1, v2, v3, v4, v5 FROM casbin_rule WHERE ptype = 'p' AND v0 = ? AND v1 = ? ALLOW FILTERING";
                let mut rules = Vec::new();

                for domain_candidate in casbin_domain_candidates(domain) {
                    let result = self
                        .session
                        .query_unpaged(query, (role, domain_candidate.as_str()))
                        .await
                        .map_err(|e| RepositoryError::Query(e.to_string()))?;

                    let rows_result = result
                        .into_rows_result()
                        .map_err(|e| RepositoryError::Query(e.to_string()))?;

                    for row in rows_result
                        .rows::<PolicyRow>()
                        .map_err(|e| RepositoryError::Query(e.to_string()))?
                    {
                        let (ptype, v0, v1, v2, v3, v4, v5) =
                            row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                        rules.push(CasbinRule {
                            ptype,
                            v0,
                            v1,
                            v2,
                            v3,
                            v4,
                            v5,
                        });
                    }
                }

                Ok(casbin_dedup_sorted_rules(rules))
            }
        )
        .await
    }
}
