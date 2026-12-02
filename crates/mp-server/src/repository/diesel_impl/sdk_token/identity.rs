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
        let row = diesel::sql_query(
            "SELECT t.tenant_ref, m.org_id, u.nickname, u.avatar_url AS picture, u.locale
             FROM public.tenants t
             JOIN mp_miniapp.miniapp m ON m.tenant_id = t.id AND m.id = $2 AND m.state = 'active'
             JOIN mp_auth.mp_user u ON u.tenant_id = t.id AND u.id = $3 AND u.state = 'active'
             WHERE t.id = $1 AND t.state = 'active' AND t.tenant_ref IS NOT NULL",
        )
        .bind::<SqlUuid, _>(context.tenant)
        .bind::<SqlUuid, _>(context.miniapp)
        .bind::<SqlUuid, _>(context.user)
        .get_result::<SubjectRow>(conn)?;
        let openid = SubjectMappingRepository::get_or_create(
            conn,
            context.tenant,
            context.user,
            SubjectTarget::Miniapp(context.miniapp),
            tenant_key,
        )?;
        let unionid = if context.scopes.iter().any(|scope| scope == "unionid") {
            Some(SubjectMappingRepository::get_or_create(
                conn,
                context.tenant,
                context.user,
                SubjectTarget::Organization(row.org_id),
                tenant_key,
            )?)
        } else {
            None
        };
        let profile = context.scopes.iter().any(|scope| scope == "profile");
        Ok(IdentitySubject {
            openid,
            unionid,
            tenant_ref: row.tenant_ref,
            name: row.nickname.filter(|_| profile),
            picture: row.picture.filter(|_| profile),
            locale: row.locale.filter(|_| profile),
        })
    })
}
