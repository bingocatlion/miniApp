//! Tenant-scoped identity data for a verified OIDC grant.

use diesel::{
    sql_types::{Nullable, Text, Uuid as SqlUuid},
    PgConnection, QueryableByName, RunQueryDsl,
};
use uuid::Uuid;

use super::{IdentityContext, RepositoryError, TenantTx};
use crate::repository::diesel_impl::{
    oauth_jwks::RsaSigningKey,
    subject_mapping::{SubjectMappingRepository, SubjectTarget},
};

/// Authorizes a signed identity token only for the same transaction facts and current key.
pub(crate) struct IdentityReceipt {
    pub context: IdentityContext,
    pub key: RsaSigningKey,
}

#[derive(QueryableByName)]
struct SubjectRow {
    #[diesel(sql_type = Text)]
    tenant_ref: String,
    #[diesel(sql_type = SqlUuid)]
    org_id: Uuid,
    #[diesel(sql_type = Nullable<Text>)]
    nickname: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    picture: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    locale: Option<String>,
}

/// Identity claims from the tenant subject mappings and the authorized profile projection.
pub(crate) struct IdentitySubject {
    pub openid: String,
    pub unionid: Option<String>,
    pub tenant_ref: String,
    pub name: Option<String>,
    pub picture: Option<String>,
    pub locale: Option<String>,
}

/// Resolves stable OpenID and optional UnionID without exposing phone numbers or email.
pub(crate) fn load_identity_subject(
    conn: &mut PgConnection,
    context: &IdentityContext,
    tenant_key: &[u8; 32],
) -> Result<IdentitySubject, RepositoryError> {
    TenantTx::run(conn, context.tenant, |conn| {
        project_identity(
            conn,
            context.tenant,
            context.miniapp,
            context.user,
            &context.scopes,
            tenant_key,
        )
    })
}

/// Projects the same pairwise identity for ID tokens and UserInfo within a tenant transaction.
pub(super) fn project_identity(
    conn: &mut PgConnection,
    tenant: Uuid,
    app: Uuid,
    user: Uuid,
    scopes: &[String],
    tenant_key: &[u8; 32],
) -> Result<IdentitySubject, RepositoryError> {
    let profile = scopes.iter().any(|scope| scope == "profile");
    let row = diesel::sql_query(
        "SELECT t.tenant_ref, m.org_id,
                    CASE WHEN $4 THEN u.nickname END AS nickname,
                    CASE WHEN $4 THEN u.avatar_url END AS picture,
                    CASE WHEN $4 THEN u.locale END AS locale
             FROM public.tenants t
             JOIN mp_miniapp.miniapp m ON m.tenant_id = t.id AND m.id = $2 AND m.state = 'active'
             JOIN mp_auth.mp_user u ON u.tenant_id = t.id AND u.id = $3 AND u.state = 'active'
             WHERE t.id = $1 AND t.state = 'active' AND t.tenant_ref IS NOT NULL",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(app)
    .bind::<SqlUuid, _>(user)
    .bind::<diesel::sql_types::Bool, _>(profile)
    .get_result::<SubjectRow>(conn)?;
    let openid = SubjectMappingRepository::get_or_create(
        conn,
        tenant,
        user,
        SubjectTarget::Miniapp(app),
        tenant_key,
    )?;
    let unionid = if scopes.iter().any(|scope| scope == "unionid") {
        Some(SubjectMappingRepository::get_or_create(
            conn,
            tenant,
            user,
            SubjectTarget::Organization(row.org_id),
            tenant_key,
        )?)
    } else {
        None
    };
    Ok(IdentitySubject {
        openid,
        unionid,
        tenant_ref: row.tenant_ref,
        name: row.nickname,
        picture: row.picture,
        locale: row.locale,
    })
}
