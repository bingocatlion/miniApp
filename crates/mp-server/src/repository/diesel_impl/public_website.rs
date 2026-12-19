//! Restricted reads of the published website settings.

use diesel::{
    prelude::*,
    sql_types::{Jsonb, Nullable, Text},
};
use serde_json::Value;

use crate::{db::DbPool, repository::RepositoryError};

#[derive(QueryableByName)]
struct PublicSetting {
    #[diesel(sql_type = Nullable<Jsonb>)]
    value: Option<Value>,
}

/// Reads one allowlisted setting through the narrow database projection.
pub(crate) async fn setting(
    pool: DbPool,
    key: &'static str,
) -> Result<Option<Value>, RepositoryError> {
    tokio::task::spawn_blocking(move || {
        let mut conn = pool.get()?;
        let row = diesel::sql_query("SELECT mp_identity.public_website_setting($1) AS value")
            .bind::<Text, _>(key)
            .get_result::<PublicSetting>(&mut conn)?;
        Ok(row.value)
    })
    .await
    .map_err(|error| RepositoryError::Internal(error.to_string()))?
}
