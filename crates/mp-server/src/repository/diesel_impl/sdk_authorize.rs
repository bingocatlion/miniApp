//! Authorization-code issuance for a first-party mini-app SDK.

use chrono::{DateTime, Utc};
use diesel::{
    sql_types::{Array, Binary, Bool, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};

use super::{host_app::RedactedBind, TenantTx};
use crate::repository::RepositoryError;

/// Validated SDK authorization inputs. Raw credentials never reach the repository.
pub(crate) struct SdkCodeRequest<'a> {
    pub tenant_id: uuid::Uuid,
    pub session: &'a [u8; 32],
    pub code: &'a [u8; 32],
    pub app_id: &'a str,
    pub scopes: &'a [String],
    pub challenge: &'a str,
    pub nonce: Option<&'a str>,
    pub now: DateTime<Utc>,
}

/// Database decision and the scope subset relevant to a refusal.
#[derive(QueryableByName)]
pub(crate) struct SdkCodeDecision {
    #[diesel(sql_type = Bool)]
    pub session_active: bool,
    #[diesel(sql_type = Bool)]
    pub account_bound: bool,
    #[diesel(sql_type = Nullable<Text>)]
    pub user_source: Option<String>,
    #[diesel(sql_type = Array<Text>)]
    pub invalid: Vec<String>,
    #[diesel(sql_type = Array<Text>)]
    pub needs_consent: Vec<String>,
    #[diesel(sql_type = Bool)]
    pub issued: bool,
}

/// Recheck the device and app policy and write the code under one statement snapshot.
pub(crate) fn issue_sdk_code(
    conn: &mut PgConnection,
    input: SdkCodeRequest<'_>,
) -> Result<SdkCodeDecision, RepositoryError> {
    TenantTx::run(conn, input.tenant_id, |conn| {
        diesel::sql_query(
            format!(
                r"{SDK_POLICY_CTE}, issued AS (
                INSERT INTO mp_auth.authorization_code
                    (code_hash, tenant_id, user_id, client_id, device_key_id, scopes,
                     code_challenge, nonce, created_at, expires_at)
                SELECT $6, $1, p.user_id, $3 || '.sdk', p.device_key_id, $5,
                       $7, $8, $4, $4 + interval '60 seconds'
                FROM policy p
                WHERE p.user_id IS NOT NULL
                  AND NOT EXISTS (SELECT 1 FROM decisions WHERE invalid OR needs_consent)
                RETURNING id
            )
            SELECT EXISTS (SELECT 1 FROM device) AS session_active,
                   EXISTS (SELECT 1 FROM device WHERE user_id IS NOT NULL) AS account_bound,
                   (SELECT user_source FROM policy) AS user_source,
                   ARRAY(SELECT scope FROM decisions WHERE invalid ORDER BY scope) AS invalid,
                   ARRAY(SELECT scope FROM decisions WHERE needs_consent ORDER BY scope) AS needs_consent,
                   EXISTS (SELECT 1 FROM issued) AS issued"
            ),
        )
        .bind::<SqlUuid, _>(input.tenant_id)
        .bind::<Binary, _>(RedactedBind(input.session.as_slice()))
        .bind::<Text, _>(input.app_id)
        .bind::<Timestamptz, _>(input.now)
        .bind::<Array<Text>, _>(input.scopes)
        .bind::<Binary, _>(RedactedBind(input.code.as_slice()))
        .bind::<Text, _>(input.challenge)
        .bind::<Nullable<Text>, _>(input.nonce)
        .get_result(conn)
        .map_err(RepositoryError::from)
    })
}

/// Live device, app and scope policy shared by authorization and token issuance.
pub(super) const SDK_POLICY_CTE: &str = r"WITH device_rows AS MATERIALIZED (
                SELECT * FROM mp_auth.resolve_device_session($2, $4)
            ), device AS (
                SELECT * FROM device_rows
                WHERE tenant_id = $1 AND (SELECT count(*) FROM device_rows) = 1
            ), policy AS (
                SELECT m.id AS miniapp_id, m.approved_scopes, h.user_source, d.user_id, d.device_key_id,
                       c.scopes AS consented, settings.auth_policy,
                       CASE plan.auth_tier WHEN 'enterprise' THEN 3 WHEN 'standard' THEN 2 ELSE 1 END AS tier
                FROM device d
                JOIN mp_miniapp.miniapp m ON m.tenant_id = d.tenant_id AND m.app_id = $3
                    AND m.state = 'active' AND m.listing NOT IN ('tenant_offline', 'platform_offline', 'delisted')
                JOIN mp_release.miniapp_host_binding b ON b.tenant_id = d.tenant_id
                    AND b.miniapp_id = m.id AND b.host_app_id = d.host_app_id AND b.state = 'approved'
                JOIN mp_identity.host_app h ON h.tenant_id = d.tenant_id AND h.id = d.host_app_id
                JOIN public.tenants t ON t.id = d.tenant_id
                LEFT JOIN mp_saas.tenant_settings settings ON settings.tenant_id = t.id
                LEFT JOIN LATERAL (
                    SELECT p.auth_tier FROM mp_saas.tenant_plan p
                    WHERE p.id = t.plan_id OR (t.plan_id IS NULL AND p.is_default)
                    ORDER BY p.id LIMIT 1
                ) plan ON true
                LEFT JOIN mp_auth.consent c ON c.tenant_id = d.tenant_id AND c.miniapp_id = m.id
                    AND c.user_id = d.user_id AND c.revoked_at IS NULL
            ), decisions AS (
                SELECT req.scope,
                       sc.scope IS NULL OR sc.deprecated
                           OR (req.scope <> 'openid' AND NOT (req.scope = ANY(p.approved_scopes)))
                           OR coalesce((p.auth_policy -> 'disabled_scopes') ? req.scope, false)
                           OR (CASE sc.min_auth_tier WHEN 'basic' THEN 1 WHEN 'standard' THEN 2
                                    WHEN 'enterprise' THEN 3 ELSE 4 END) > p.tier AS invalid,
                       sc.reconfirm_each_time OR (sc.consent_required
                           AND NOT coalesce(req.scope = ANY(p.consented), false)) AS needs_consent
                FROM policy p
                CROSS JOIN unnest($5::text[]) req(scope)
                LEFT JOIN mp_auth.scope_catalog sc ON sc.scope = req.scope)";
