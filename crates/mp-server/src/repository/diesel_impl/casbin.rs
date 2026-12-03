//! Diesel Casbin Repository 实现

use async_trait::async_trait;
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Jsonb, Uuid as SqlUuid};
#[cfg(feature = "redis-cache")]
use diesel::sql_types::{Bool, Integer, Nullable};
use uuid::Uuid;

use super::tenant_tx::{SystemScope, TenantTx};
use crate::db::DbPool;
use crate::repository::{
    casbin_dedup_sorted_rules, casbin_dedup_sorted_strings, casbin_domain_candidates,
    casbin_non_empty_filtered_fields, casbin_repository_slow_query_threshold,
    log_casbin_repository_slow_operation, CasbinFilter, CasbinRepository, CasbinRule,
    RepositoryError,
};
use crate::schema::casbin_rule;

/// Inserts only missing rows. Callers serialize writes to existing domains in their transaction.
pub(super) fn insert_policy_batch(
    conn: &mut PgConnection,
    rules: &[CasbinRule],
) -> Result<(), RepositoryError> {
    let payload = serde_json::to_value(rules)
        .map_err(|error| RepositoryError::Serialization(error.to_string()))?;
    diesel::sql_query(
        "WITH incoming AS (
             SELECT DISTINCT * FROM jsonb_to_recordset($1)
                 AS rule(ptype text, v0 text, v1 text, v2 text, v3 text, v4 text, v5 text)
         )
         INSERT INTO public.casbin_rule (app_id, ptype, v0, v1, v2, v3, v4, v5)
         SELECT $2, rule.* FROM incoming rule
         WHERE NOT EXISTS (
             SELECT 1 FROM public.casbin_rule existing
             WHERE (existing.ptype, existing.v0, existing.v1, existing.v2, existing.v3, existing.v4, existing.v5)
                 = (rule.ptype, rule.v0, rule.v1, rule.v2, rule.v3, rule.v4, rule.v5)
         )",
    )
    .bind::<Jsonb, _>(payload)
    .bind::<BigInt, _>(crate::config::get_default_app_id())
    .execute(conn)?;
    Ok(())
}

/// Casbin 规则 ORM 模型
#[derive(Debug, Clone, Queryable, Selectable)]
#[diesel(table_name = casbin_rule)]
struct CasbinRuleRow {
    #[allow(dead_code)]
    pub id: i32,
    pub ptype: String,
    pub v0: String,
    pub v1: String,
    pub v2: String,
    pub v3: String,
    pub v4: String,
    pub v5: String,
    #[allow(dead_code)]
    pub app_id: i64,
}

impl From<CasbinRuleRow> for CasbinRule {
    fn from(row: CasbinRuleRow) -> Self {
        CasbinRule {
            ptype: row.ptype,
            v0: row.v0,
            v1: row.v1,
            v2: row.v2,
            v3: row.v3,
            v4: row.v4,
            v5: row.v5,
        }
    }
}

/// 新建 Casbin 规则
#[derive(Debug, Clone, Insertable)]
#[diesel(table_name = casbin_rule)]
struct NewCasbinRule {
    pub app_id: i64,
    pub ptype: String,
    pub v0: String,
    pub v1: String,
    pub v2: String,
    pub v3: String,
    pub v4: String,
    pub v5: String,
}

impl From<CasbinRule> for NewCasbinRule {
    fn from(rule: CasbinRule) -> Self {
        NewCasbinRule {
            app_id: crate::config::get_default_app_id(),
            ptype: rule.ptype,
            v0: rule.v0,
            v1: rule.v1,
            v2: rule.v2,
            v3: rule.v3,
            v4: rule.v4,
            v5: rule.v5,
        }
    }
}

/// Diesel Casbin Repository
pub struct DieselCasbinRepository {
    pool: DbPool,
}

/// Revision plus optional row fingerprint from a single PostgreSQL snapshot.
#[cfg(feature = "redis-cache")]
#[derive(Clone, Copy, QueryableByName)]
pub(crate) struct PolicyFingerprint {
    #[diesel(sql_type = BigInt)]
    pub revision: i64,
    #[diesel(sql_type = Nullable<BigInt>)]
    pub count: Option<i64>,
    #[diesel(sql_type = Nullable<Integer>)]
    pub max_id: Option<i32>,
}

impl DieselCasbinRepository {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }

    /// Uses the committed revision for frequent checks, and count/max(id) for the offline scan.
    #[cfg(feature = "redis-cache")]
    pub(crate) async fn policy_fingerprint(
        pool: DbPool,
        scan: bool,
    ) -> Result<PolicyFingerprint, RepositoryError> {
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            Ok(diesel::sql_query(
                "SELECT revision,
                   CASE WHEN $1 THEN (SELECT count(*) FROM public.casbin_rule) END AS count,
                   CASE WHEN $1 THEN (SELECT max(id) FROM public.casbin_rule) END AS max_id
                 FROM mp_identity.casbin_policy_revision WHERE singleton",
            )
            .bind::<Bool, _>(scan)
            .get_result(&mut conn)?)
        })
        .await
        .map_err(|error| RepositoryError::Internal(error.to_string()))?
    }

    /// Lists only the tenant identifiers whose catalog policy must be initialized.
    pub async fn catalog_tenants(pool: DbPool) -> Result<Vec<Uuid>, RepositoryError> {
        #[derive(QueryableByName)]
        struct TenantId {
            #[diesel(sql_type = SqlUuid)]
            tenant_id: Uuid,
        }
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            TenantTx::run_system(&mut conn, SystemScope::IdentityLookup, |conn| {
                let mut ids = Vec::new();
                let mut after = Uuid::nil();
                loop {
                    let page = diesel::sql_query(
                        "SELECT tenant_id FROM mp_identity.casbin_catalog_tenants($1,$2)",
                    )
                    .bind::<SqlUuid, _>(after)
                    .bind::<BigInt, _>(1000)
                    .load::<TenantId>(conn)?;
                    let Some(last) = page.last() else { break };
                    after = last.tenant_id;
                    ids.extend(page.into_iter().map(|row| row.tenant_id));
                }
                Ok(ids)
            })
        })
        .await
        .map_err(|error| RepositoryError::Internal(error.to_string()))?
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_casbin_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            casbin_repository_slow_query_threshold(),
        );
        result
    }
}

#[async_trait]
impl CasbinRepository for DieselCasbinRepository {
    async fn get_roles_for_user(
        &self,
        user_id: &str,
        domain: &str,
    ) -> Result<Vec<String>, RepositoryError> {
        self.observe_slow_query("casbin_repository.diesel.get_roles_for_user", async move {
            let pool = self.pool.clone();
            let user_id = user_id.to_string();
            let domain_candidates = casbin_domain_candidates(domain);

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                // 查询 ptype='g' 的规则: g, user_id, role, domain
                let roles: Vec<String> = casbin_rule::table
                    .filter(casbin_rule::ptype.eq("g"))
                    .filter(casbin_rule::v0.eq(&user_id))
                    .filter(casbin_rule::v2.eq_any(&domain_candidates))
                    .select(casbin_rule::v1)
                    .distinct()
                    .load(&mut conn)?;

                Ok(casbin_dedup_sorted_strings(roles))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn add_role_for_user(
        &self,
        user_id: &str,
        role: &str,
        domain: &str,
    ) -> Result<(), RepositoryError> {
        self.observe_slow_query("casbin_repository.diesel.add_role_for_user", async move {
            let pool = self.pool.clone();
            let user_id = user_id.to_string();
            let role = role.to_string();
            let domain = domain.to_string();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let exists: i64 = casbin_rule::table
                    .filter(casbin_rule::ptype.eq("g"))
                    .filter(casbin_rule::v0.eq(&user_id))
                    .filter(casbin_rule::v1.eq(&role))
                    .filter(casbin_rule::v2.eq(&domain))
                    .filter(casbin_rule::v3.eq(""))
                    .filter(casbin_rule::v4.eq(""))
                    .filter(casbin_rule::v5.eq(""))
                    .count()
                    .get_result(&mut conn)?;

                if exists == 0 {
                    let new_rule = NewCasbinRule {
                        app_id: crate::config::get_default_app_id(),
                        ptype: "g".to_string(),
                        v0: user_id,
                        v1: role,
                        v2: domain,
                        v3: String::new(),
                        v4: String::new(),
                        v5: String::new(),
                    };
                    diesel::insert_into(casbin_rule::table)
                        .values(&new_rule)
                        .execute(&mut conn)?;
                }

                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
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
            "casbin_repository.diesel.remove_role_for_user",
            async move {
                let pool = self.pool.clone();
                let user_id = user_id.to_string();
                let role = role.to_string();
                let domain = domain.to_string();

                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;

                    diesel::delete(
                        casbin_rule::table
                            .filter(casbin_rule::ptype.eq("g"))
                            .filter(casbin_rule::v0.eq(&user_id))
                            .filter(casbin_rule::v1.eq(&role))
                            .filter(casbin_rule::v2.eq(&domain)),
                    )
                    .execute(&mut conn)?;

                    Ok(())
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn load_policies(&self) -> Result<Vec<CasbinRule>, RepositoryError> {
        self.observe_slow_query("casbin_repository.diesel.load_policies", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let rows: Vec<CasbinRuleRow> = casbin_rule::table.load(&mut conn)?;

                Ok(casbin_dedup_sorted_rules(
                    rows.into_iter().map(CasbinRule::from).collect(),
                ))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn save_policy(&self, rule: CasbinRule) -> Result<(), RepositoryError> {
        self.observe_slow_query("casbin_repository.diesel.save_policy", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let exists: i64 = casbin_rule::table
                    .filter(casbin_rule::ptype.eq(&rule.ptype))
                    .filter(casbin_rule::v0.eq(&rule.v0))
                    .filter(casbin_rule::v1.eq(&rule.v1))
                    .filter(casbin_rule::v2.eq(&rule.v2))
                    .filter(casbin_rule::v3.eq(&rule.v3))
                    .filter(casbin_rule::v4.eq(&rule.v4))
                    .filter(casbin_rule::v5.eq(&rule.v5))
                    .count()
                    .get_result(&mut conn)?;

                if exists == 0 {
                    let new_rule = NewCasbinRule::from(rule);
                    diesel::insert_into(casbin_rule::table)
                        .values(&new_rule)
                        .execute(&mut conn)?;
                }

                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn save_policies(&self, rules: Vec<CasbinRule>) -> Result<(), RepositoryError> {
        if rules.is_empty() {
            return Ok(());
        }
        self.observe_slow_query("casbin_repository.diesel.save_policies", async move {
            let pool = self.pool.clone();
            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                conn.transaction::<_, RepositoryError, _>(|conn| {
                    conn.batch_execute(
                        "LOCK TABLE public.casbin_rule IN SHARE ROW EXCLUSIVE MODE",
                    )?;
                    insert_policy_batch(conn, &rules)
                })
            })
            .await
            .map_err(|error| RepositoryError::Internal(error.to_string()))?
        })
        .await
    }

    async fn remove_policy(&self, rule: CasbinRule) -> Result<(), RepositoryError> {
        self.observe_slow_query("casbin_repository.diesel.remove_policy", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                diesel::delete(
                    casbin_rule::table
                        .filter(casbin_rule::ptype.eq(&rule.ptype))
                        .filter(casbin_rule::v0.eq(&rule.v0))
                        .filter(casbin_rule::v1.eq(&rule.v1))
                        .filter(casbin_rule::v2.eq(&rule.v2))
                        .filter(casbin_rule::v3.eq(&rule.v3))
                        .filter(casbin_rule::v4.eq(&rule.v4))
                        .filter(casbin_rule::v5.eq(&rule.v5)),
                )
                .execute(&mut conn)?;

                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn remove_policies(&self, rules: Vec<CasbinRule>) -> Result<(), RepositoryError> {
        self.observe_slow_query("casbin_repository.diesel.remove_policies", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                for rule in rules {
                    diesel::delete(
                        casbin_rule::table
                            .filter(casbin_rule::ptype.eq(&rule.ptype))
                            .filter(casbin_rule::v0.eq(&rule.v0))
                            .filter(casbin_rule::v1.eq(&rule.v1))
                            .filter(casbin_rule::v2.eq(&rule.v2))
                            .filter(casbin_rule::v3.eq(&rule.v3))
                            .filter(casbin_rule::v4.eq(&rule.v4))
                            .filter(casbin_rule::v5.eq(&rule.v5)),
                    )
                    .execute(&mut conn)?;
                }

                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn clear_policies(&self) -> Result<(), RepositoryError> {
        self.observe_slow_query("casbin_repository.diesel.clear_policies", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                diesel::delete(casbin_rule::table).execute(&mut conn)?;

                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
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
            "casbin_repository.diesel.remove_filtered_policies",
            async move {
                let filtered_fields = casbin_non_empty_filtered_fields(field_index, &field_values)?;

                let pool = self.pool.clone();
                let ptype = ptype.to_string();

                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;

                    // 先查询匹配的记录 ID
                    let mut query = casbin_rule::table
                        .filter(casbin_rule::ptype.eq(&ptype))
                        .into_boxed();

                    for (idx, value) in filtered_fields.iter() {
                        query = match *idx {
                            0 => query.filter(casbin_rule::v0.eq(value)),
                            1 => query.filter(casbin_rule::v1.eq(value)),
                            2 => query.filter(casbin_rule::v2.eq(value)),
                            3 => query.filter(casbin_rule::v3.eq(value)),
                            4 => query.filter(casbin_rule::v4.eq(value)),
                            5 => query.filter(casbin_rule::v5.eq(value)),
                            _ => {
                                return Err(RepositoryError::Validation(format!(
                                    "Invalid Casbin field index: {} (valid range: 0..=5)",
                                    idx
                                )));
                            }
                        };
                    }

                    // 获取匹配的 ID 列表
                    let ids: Vec<i32> = query.select(casbin_rule::id).load(&mut conn)?;

                    // 逐个删除 (或使用 IN 查询)
                    if !ids.is_empty() {
                        diesel::delete(casbin_rule::table.filter(casbin_rule::id.eq_any(ids)))
                            .execute(&mut conn)?;
                    }

                    Ok(())
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn find_policies(
        &self,
        filter: CasbinFilter,
    ) -> Result<Vec<CasbinRule>, RepositoryError> {
        self.observe_slow_query("casbin_repository.diesel.find_policies", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let mut query = casbin_rule::table.into_boxed();

                if let Some(ref ptype) = filter.ptype {
                    query = query.filter(casbin_rule::ptype.eq(ptype));
                }

                if let Some(ref subject) = filter.subject {
                    query = query.filter(casbin_rule::v0.eq(subject));
                }

                if let Some(ref domain) = filter.domain {
                    query = query.filter(casbin_rule::v1.eq(domain));
                }

                if let Some(ref object) = filter.object {
                    query = query.filter(casbin_rule::v2.eq(object));
                }

                if let Some(ref action) = filter.action {
                    query = query.filter(casbin_rule::v3.eq(action));
                }

                let rows: Vec<CasbinRuleRow> = query.load(&mut conn)?;

                Ok(casbin_dedup_sorted_rules(
                    rows.into_iter().map(CasbinRule::from).collect(),
                ))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn get_roles_in_domain(&self, domain: &str) -> Result<Vec<String>, RepositoryError> {
        self.observe_slow_query("casbin_repository.diesel.get_roles_in_domain", async move {
            let pool = self.pool.clone();
            let domain_candidates = casbin_domain_candidates(domain);

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                // 查询 ptype='p' 的规则，获取唯一的 v0 (角色)
                let roles: Vec<String> = casbin_rule::table
                    .filter(casbin_rule::ptype.eq("p"))
                    .filter(casbin_rule::v1.eq_any(&domain_candidates))
                    .select(casbin_rule::v0)
                    .distinct()
                    .load(&mut conn)?;

                Ok(casbin_dedup_sorted_strings(roles))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn get_users_for_role(
        &self,
        role: &str,
        domain: &str,
    ) -> Result<Vec<String>, RepositoryError> {
        self.observe_slow_query("casbin_repository.diesel.get_users_for_role", async move {
            let pool = self.pool.clone();
            let role = role.to_string();
            let domain_candidates = casbin_domain_candidates(domain);

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let users: Vec<String> = casbin_rule::table
                    .filter(casbin_rule::ptype.eq("g"))
                    .filter(casbin_rule::v1.eq(&role))
                    .filter(casbin_rule::v2.eq_any(&domain_candidates))
                    .select(casbin_rule::v0)
                    .distinct()
                    .load(&mut conn)?;

                Ok(casbin_dedup_sorted_strings(users))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn has_policy(&self, rule: &CasbinRule) -> Result<bool, RepositoryError> {
        self.observe_slow_query("casbin_repository.diesel.has_policy", async move {
            let pool = self.pool.clone();
            let rule = rule.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let count: i64 = casbin_rule::table
                    .filter(casbin_rule::ptype.eq(&rule.ptype))
                    .filter(casbin_rule::v0.eq(&rule.v0))
                    .filter(casbin_rule::v1.eq(&rule.v1))
                    .filter(casbin_rule::v2.eq(&rule.v2))
                    .filter(casbin_rule::v3.eq(&rule.v3))
                    .filter(casbin_rule::v4.eq(&rule.v4))
                    .filter(casbin_rule::v5.eq(&rule.v5))
                    .count()
                    .get_result(&mut conn)?;

                Ok(count > 0)
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn get_policies_for_role(
        &self,
        role: &str,
        domain: &str,
    ) -> Result<Vec<CasbinRule>, RepositoryError> {
        self.observe_slow_query(
            "casbin_repository.diesel.get_policies_for_role",
            async move {
                let pool = self.pool.clone();
                let role = role.to_string();
                let domain_candidates = casbin_domain_candidates(domain);

                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;

                    let rows: Vec<CasbinRuleRow> = casbin_rule::table
                        .filter(casbin_rule::ptype.eq("p"))
                        .filter(casbin_rule::v0.eq(&role))
                        .filter(casbin_rule::v1.eq_any(&domain_candidates))
                        .load(&mut conn)?;

                    Ok(casbin_dedup_sorted_rules(
                        rows.into_iter().map(CasbinRule::from).collect(),
                    ))
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }
}
