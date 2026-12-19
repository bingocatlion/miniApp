//! Restricted lookup of the public profile for a verified console domain.

use diesel::{
    prelude::*,
    sql_types::{Array, Nullable, Text, Uuid as SqlUuid},
};
use serde::Serialize;
use uuid::Uuid;

use crate::{db::DbPool, repository::RepositoryError};

#[derive(QueryableByName, Serialize)]
pub(crate) struct BrandingRecord {
    #[diesel(sql_type = SqlUuid)]
    pub tenant_id: Uuid,
    #[diesel(sql_type = Text)]
    pub name: String,
    #[diesel(sql_type = Text)]
    pub primary_color: String,
    #[diesel(sql_type = Text)]
    pub default_locale: String,
    #[diesel(sql_type = Array<Nullable<Text>>)]
    pub locales: Vec<Option<String>>,
    #[diesel(sql_type = Nullable<Text>)]
    pub issuer_host: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    pub logo_bucket: Option<String>,
    #[diesel(sql_type = Nullable<Text>)]
    pub logo_key: Option<String>,
}

/// Reads only the narrow public projection available to the serving database role.
pub(crate) async fn find(
    pool: DbPool,
    domain: String,
) -> Result<Option<BrandingRecord>, RepositoryError> {
    tokio::task::spawn_blocking(move || {
        let mut conn = pool.get()?;
        Ok(
            diesel::sql_query("SELECT * FROM mp_identity.public_tenant_branding($1)")
                .bind::<Text, _>(domain)
                .get_result(&mut conn)
                .optional()?,
        )
    })
    .await
    .map_err(|error| RepositoryError::Internal(error.to_string()))?
}
