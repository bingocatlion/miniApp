//! PostgreSQL policy for first-party miniapp SDK grants.

use std::fmt;

use chrono::{DateTime, Utc};
use diesel::{
    pg::Pg,
    result::QueryResult,
    serialize::{self, Output, ToSql},
    sql_types::{Array, Binary, Bool, Nullable, Text, Timestamptz, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

/// Preserves the digest on the wire and masks its value in Diesel instrumentation.
pub(super) struct RedactedDigest<'a>(pub(super) &'a [u8]);

impl fmt::Debug for RedactedDigest<'_> {
    /// Formats a bind without exposing the digest.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

impl ToSql<Binary, Pg> for RedactedDigest<'_> {
    /// Binds the original digest bytes.
    fn to_sql<'a>(&'a self, output: &mut Output<'a, '_, Pg>) -> serialize::Result {
        <[u8] as ToSql<Binary, Pg>>::to_sql(self.0, output)
    }
}

/// Serializes a grant with account revocation before locking any credential rows.
pub(super) fn lock_grant_account(
    conn: &mut PgConnection,
    tenant: Uuid,
    user: Uuid,
) -> QueryResult<()> {
    diesel::sql_query("SELECT id FROM mp_auth.mp_user WHERE tenant_id = $1 AND id = $2 FOR SHARE")
        .bind::<SqlUuid, _>(tenant)
        .bind::<SqlUuid, _>(user)
        .execute(conn)?;
    Ok(())
}

/// Validated SDK authorization inputs. Raw credentials never reach the repository.
pub struct SdkCodeRequest<'a> {
    pub tenant_id: Uuid,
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
pub struct SdkCodeDecision {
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

/// Rechecks device and app policy and writes the code in the caller’s Auth tenant transaction.
pub fn issue_sdk_code(
    conn: &mut PgConnection,
    input: SdkCodeRequest<'_>,
) -> QueryResult<SdkCodeDecision> {
    lock_device_account(conn, &input)?;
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
        .bind::<Binary, _>(RedactedDigest(input.session.as_slice()))
        .bind::<Text, _>(input.app_id)
        .bind::<Timestamptz, _>(input.now)
        .bind::<Array<Text>, _>(input.scopes)
        .bind::<Binary, _>(RedactedDigest(input.code.as_slice()))
        .bind::<Text, _>(input.challenge)
        .bind::<Nullable<Text>, _>(input.nonce)
        .get_result(conn)
}

/// Developer client and redirect bound to one device authorization request.
pub struct DeveloperCodeRequest<'a> {
    pub authorization: SdkCodeRequest<'a>,
    pub client_id: &'a str,
    pub redirect_uri: Option<&'a str>,
    pub locale: &'a str,
}

/// Tenant-scoped authorization decision and localized consent text.
#[derive(QueryableByName)]
pub struct DeveloperCodeDecision {
    #[diesel(sql_type = Bool)]
    pub session_active: bool,
    #[diesel(sql_type = Nullable<Text>)]
    pub user_source: Option<String>,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    pub user_id: Option<Uuid>,
    #[diesel(sql_type = Nullable<SqlUuid>)]
    pub device_key_id: Option<Uuid>,
    #[diesel(sql_type = Nullable<Text>)]
    pub app_name: Option<String>,
    #[diesel(sql_type = Bool)]
    pub redirect_allowed: bool,
    #[diesel(sql_type = Array<Text>)]
    pub invalid: Vec<String>,
    #[diesel(sql_type = Array<Text>)]
    pub needs_consent: Vec<String>,
    #[diesel(sql_type = Array<Text>)]
    pub titles: Vec<String>,
    #[diesel(sql_type = Array<Text>)]
    pub descriptions: Vec<String>,
    #[diesel(sql_type = Bool)]
    pub issued: bool,
}

/// Issues a developer code only when the same tenant snapshot authorizes the entire request.
pub fn issue_developer_code(
    conn: &mut PgConnection,
    input: DeveloperCodeRequest<'_>,
) -> QueryResult<DeveloperCodeDecision> {
    let auth = input.authorization;
    lock_device_account(conn, &auth)?;
    diesel::sql_query(format!(
        "{SDK_POLICY_CTE}{DEVELOPER_CLIENT_CTE}{DEVELOPER_AUTHORIZATION}"
    ))
    .bind::<SqlUuid, _>(auth.tenant_id)
    .bind::<Binary, _>(RedactedDigest(auth.session.as_slice()))
    .bind::<Text, _>(auth.app_id)
    .bind::<Timestamptz, _>(auth.now)
    .bind::<Array<Text>, _>(auth.scopes)
    .bind::<Binary, _>(RedactedDigest(auth.code.as_slice()))
    .bind::<Text, _>(auth.challenge)
    .bind::<Nullable<Text>, _>(auth.nonce)
    .bind::<Text, _>(input.client_id)
    .bind::<Nullable<Text>, _>(input.redirect_uri)
    .bind::<Text, _>(input.locale)
    .get_result(conn)
}

/// Verified consent submitted by the same device that initiated authorization.
pub struct DeveloperConsentRequest<'a> {
    pub authorization: SdkCodeRequest<'a>,
    pub client_id: &'a str,
    pub redirect_uri: Option<&'a str>,
    pub user_id: Uuid,
    pub device_key_id: Uuid,
    pub displayed: &'a [String],
    pub approved: &'a [String],
}

/// Actual scopes recorded for an authorization code issued after consent.
#[derive(QueryableByName)]
pub struct DeveloperConsentCode {
    #[diesel(sql_type = SqlUuid)]
    pub miniapp_id: Uuid,
    #[diesel(sql_type = Array<Text>)]
    pub scopes: Vec<String>,
    #[diesel(sql_type = Bool)]
    pub first_grant: bool,
}

/// Rechecks current policy, merges persistent consent and issues the code atomically.
pub fn approve_developer_consent(
    conn: &mut PgConnection,
    input: DeveloperConsentRequest<'_>,
) -> QueryResult<Option<DeveloperConsentCode>> {
    let auth = input.authorization;
    lock_grant_account(conn, auth.tenant_id, input.user_id)?;
    diesel::sql_query(format!(
        "{SDK_POLICY_CTE}{DEVELOPER_CLIENT_CTE}{DEVELOPER_CONSENT}"
    ))
    .bind::<SqlUuid, _>(auth.tenant_id)
    .bind::<Binary, _>(RedactedDigest(auth.session.as_slice()))
    .bind::<Text, _>(auth.app_id)
    .bind::<Timestamptz, _>(auth.now)
    .bind::<Array<Text>, _>(auth.scopes)
    .bind::<Binary, _>(RedactedDigest(auth.code.as_slice()))
    .bind::<Text, _>(auth.challenge)
    .bind::<Nullable<Text>, _>(auth.nonce)
    .bind::<Text, _>(input.client_id)
    .bind::<Nullable<Text>, _>(input.redirect_uri)
    .bind::<SqlUuid, _>(input.user_id)
    .bind::<SqlUuid, _>(input.device_key_id)
    .bind::<Array<Text>, _>(input.displayed)
    .bind::<Array<Text>, _>(input.approved)
    .get_result(conn)
    .optional()
}

/// Locks the bound account before evaluating authorization policy for an existing device session.
fn lock_device_account(conn: &mut PgConnection, input: &SdkCodeRequest<'_>) -> QueryResult<()> {
    diesel::sql_query(
        "WITH matches AS MATERIALIZED (SELECT * FROM mp_auth.resolve_device_session($2, $3))
         SELECT u.id FROM matches d JOIN mp_auth.mp_user u
           ON u.tenant_id = d.tenant_id AND u.id = d.user_id
         WHERE d.tenant_id = $1 AND (SELECT count(*) FROM matches) = 1 FOR SHARE OF u",
    )
    .bind::<SqlUuid, _>(input.tenant_id)
    .bind::<Binary, _>(RedactedDigest(input.session.as_slice()))
    .bind::<Timestamptz, _>(input.now)
    .execute(conn)?;
    Ok(())
}

/// Current tenant, device and permission scope for a code exchange or refresh.
pub(super) struct SdkApplicationPolicy<'a> {
    pub tenant_id: Uuid,
    pub session: &'a [u8; 32],
    pub app_id: &'a str,
    pub scopes: &'a [String],
    pub user_id: Uuid,
    pub device_key_id: Uuid,
    pub now: DateTime<Utc>,
}

/// Returns the authorized application in the caller’s Auth tenant transaction.
pub(super) fn current_sdk_application(
    conn: &mut PgConnection,
    input: SdkApplicationPolicy<'_>,
) -> QueryResult<Option<Uuid>> {
    Ok(diesel::sql_query(format!(
        "{SDK_POLICY_CTE}
         SELECT miniapp_id FROM policy
         WHERE user_id = $6 AND device_key_id = $7
           AND NOT EXISTS (SELECT 1 FROM decisions WHERE invalid OR needs_consent)"
    ))
    .bind::<SqlUuid, _>(input.tenant_id)
    .bind::<Binary, _>(RedactedDigest(input.session.as_slice()))
    .bind::<Text, _>(input.app_id)
    .bind::<Timestamptz, _>(input.now)
    .bind::<Array<Text>, _>(input.scopes)
    .bind::<SqlUuid, _>(input.user_id)
    .bind::<SqlUuid, _>(input.device_key_id)
    .get_result::<MiniAppRow>(conn)
    .optional()?
    .map(|row| row.miniapp_id))
}

#[derive(QueryableByName)]
struct MiniAppRow {
    #[diesel(sql_type = SqlUuid)]
    miniapp_id: Uuid,
}

/// Live device, app and scope policy shared by authorization and token issuance.
const SDK_POLICY_CTE: &str = r"WITH device_rows AS MATERIALIZED (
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
                       sc.reconfirm_each_time AS reconfirm, sc.consent_required,
                       sc.reconfirm_each_time OR (sc.consent_required
                           AND NOT coalesce(req.scope = ANY(p.consented), false)) AS needs_consent
                FROM policy p
                CROSS JOIN unnest($5::text[]) req(scope)
                LEFT JOIN mp_auth.scope_catalog sc ON sc.scope = req.scope)";

/// Adds confidential-client identity, exact redirect, and sandbox issuer provenance.
const DEVELOPER_CLIENT_CTE: &str = r", developer AS (
    SELECT p.miniapp_id, p.user_id, p.device_key_id, p.user_source, m.name AS app_name, d.created_at AS auth_time,
           ($10::text IS NULL OR $10 = ANY(c.redirect_uris)) AS redirect_allowed
    FROM policy p
    JOIN device d ON d.device_key_id = p.device_key_id
    JOIN mp_miniapp.miniapp m ON m.tenant_id = d.tenant_id AND m.id = p.miniapp_id
    JOIN mp_auth.oauth_client c ON c.tenant_id = d.tenant_id AND c.miniapp_id = p.miniapp_id
        AND c.client_id = $9
    JOIN mp_auth.device_session s ON s.tenant_id = d.tenant_id AND s.device_key_id = d.device_key_id
        AND s.token_hash = $2 AND s.created_at = d.created_at
    WHERE (c.environment = 'production' AND c.client_id = $3)
       OR (c.environment = 'sandbox' AND c.client_id = $3 || '.sandbox'
           AND s.host_key_environment = 'sandbox')
)";

/// Selects localized consent and directly issues codes covered by existing permission.
const DEVELOPER_AUTHORIZATION: &str = r", required_consent AS (
    SELECT q.scope,
           coalesce(sc.title_i18n ->> $11, sc.title_i18n ->> 'zh-CN', sc.title_i18n ->> 'en', q.scope) AS title,
           coalesce(sc.description_i18n ->> $11, sc.description_i18n ->> 'zh-CN', sc.description_i18n ->> 'en', '') AS description
    FROM decisions q
    JOIN mp_auth.scope_catalog sc ON sc.scope = q.scope
    WHERE q.needs_consent AND EXISTS (SELECT 1 FROM developer WHERE redirect_allowed AND user_id IS NOT NULL)
), issued AS (
    INSERT INTO mp_auth.authorization_code
        (code_hash, tenant_id, user_id, client_id, device_key_id, scopes,
         code_challenge, nonce, redirect_uri, created_at, expires_at, auth_time)
    SELECT $6, $1, d.user_id, $9, d.device_key_id, $5, $7, $8, $10, $4, $4 + interval '60 seconds', d.auth_time
    FROM developer d
    WHERE d.redirect_allowed AND d.user_id IS NOT NULL
      AND NOT EXISTS (SELECT 1 FROM decisions WHERE invalid OR needs_consent)
    RETURNING id
)
SELECT EXISTS (SELECT 1 FROM device) AS session_active,
       (SELECT user_source FROM developer) AS user_source,
       (SELECT user_id FROM developer) AS user_id,
       (SELECT device_key_id FROM developer) AS device_key_id,
       (SELECT app_name FROM developer) AS app_name,
       coalesce((SELECT redirect_allowed FROM developer), false) AS redirect_allowed,
       ARRAY(SELECT scope FROM decisions WHERE invalid
             AND EXISTS (SELECT 1 FROM developer WHERE redirect_allowed AND user_id IS NOT NULL)
             ORDER BY scope) AS invalid,
       ARRAY(SELECT scope FROM required_consent ORDER BY scope) AS needs_consent,
       ARRAY(SELECT title FROM required_consent ORDER BY scope) AS titles,
       ARRAY(SELECT description FROM required_consent ORDER BY scope) AS descriptions,
       EXISTS (SELECT 1 FROM issued) AS issued";

/// Merges concurrent grants using the conflict row and never persists reconfirmed scopes.
const DEVELOPER_CONSENT: &str = r", eligible AS (
    SELECT d.*, mp_platform.uuid_v7() AS new_consent_id FROM developer d
    WHERE d.redirect_allowed AND d.user_id = $11 AND d.device_key_id = $12
      AND $14::text[] <@ $13::text[]
      AND NOT EXISTS (SELECT 1 FROM decisions
                      WHERE invalid OR (needs_consent AND NOT scope = ANY($13)))
), grant_scopes AS (
    SELECT ARRAY(SELECT scope FROM decisions
                 WHERE consent_required AND NOT reconfirm AND scope = ANY($14)
                 ORDER BY scope) AS scopes
), consent AS (
    INSERT INTO mp_auth.consent AS existing (id, tenant_id, user_id, miniapp_id, scopes, granted_at)
    SELECT e.new_consent_id, $1, e.user_id, e.miniapp_id, grant_scopes.scopes, $4
    FROM eligible e CROSS JOIN grant_scopes
    ON CONFLICT (user_id, miniapp_id) DO UPDATE SET
      scopes = ARRAY(SELECT DISTINCT scope FROM unnest(EXCLUDED.scopes ||
                 CASE WHEN existing.revoked_at IS NULL THEN existing.scopes ELSE ARRAY[]::text[] END
               ) AS combined(scope) ORDER BY scope),
      granted_at = CASE WHEN existing.revoked_at IS NOT NULL OR NOT EXCLUDED.scopes <@ existing.scopes
                        THEN EXCLUDED.granted_at ELSE existing.granted_at END,
      revoked_at = NULL, revoked_by = NULL
    WHERE existing.tenant_id = EXCLUDED.tenant_id
    RETURNING id, miniapp_id, user_id, scopes
), issued AS (
    INSERT INTO mp_auth.authorization_code
        (code_hash, tenant_id, user_id, client_id, device_key_id, scopes,
         code_challenge, nonce, redirect_uri, created_at, expires_at, auth_time)
    SELECT $6, $1, e.user_id, $9, e.device_key_id,
           ARRAY(SELECT q.scope FROM decisions q
                 WHERE (q.reconfirm AND q.scope = ANY($14))
                    OR (NOT q.reconfirm AND (NOT q.consent_required OR q.scope = ANY(c.scopes)))
                 ORDER BY q.scope),
           $7, $8, $10, $4, $4 + interval '60 seconds', e.auth_time
    FROM eligible e JOIN consent c USING (miniapp_id, user_id)
    RETURNING scopes
)
SELECT e.miniapp_id, issued.scopes, c.id = e.new_consent_id AS first_grant
FROM eligible e JOIN consent c USING (miniapp_id, user_id) CROSS JOIN issued";
