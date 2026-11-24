//! Publish pointers with Meilisearch's atomic index swap while retaining both physical index names.

use super::{map_engine_error, MeilisearchAdapter};
use crate::search::error::{SearchError, SearchResult};
use meilisearch_sdk::{
    client::SwapIndexes,
    errors::{Error, ErrorCode},
    indexes::Index,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const POINTER_ID: &str = "target";

#[derive(Deserialize, Serialize)]
struct AliasPointer {
    id: String,
    target: String,
}

/// Reserves an index name separate from a tenant's document indices.
fn pointer_index(alias: &str) -> String {
    format!("{alias}_mp_alias")
}

impl MeilisearchAdapter {
    /// Reads the current generation pointer from Meilisearch.
    pub(super) async fn read_alias(&self, alias: &str) -> SearchResult<Option<String>> {
        let target = match self
            .client
            .index(pointer_index(alias))
            .get_document::<AliasPointer>(POINTER_ID)
            .await
        {
            Ok(pointer) => Some(pointer.target),
            Err(Error::Meilisearch(error))
                if matches!(
                    error.error_code,
                    ErrorCode::IndexNotFound | ErrorCode::DocumentNotFound
                ) =>
            {
                None
            }
            Err(error) => return Err(map_engine_error(error)),
        };
        tracing::debug!(
            engine = "meilisearch",
            found = target.is_some(),
            "search alias target read"
        );
        Ok(target)
    }

    /// Stages a new pointer and swaps it into the stable alias metadata index.
    pub(super) async fn publish_alias(&self, alias: &str, target: &str) -> SearchResult<()> {
        let active = pointer_index(alias);
        if target == alias || target == active {
            return Err(SearchError::InvalidSchemaError(
                "Meilisearch alias must point to a physical document index".into(),
            ));
        }
        match self.client.get_index(target).await {
            Ok(_) => {}
            Err(Error::Meilisearch(error)) if error.error_code == ErrorCode::IndexNotFound => {
                return Err(SearchError::IndexNotFoundError(target.into()));
            }
            Err(error) => return Err(map_engine_error(error)),
        }

        match self.read_alias(alias).await? {
            Some(current) if current == target => return Ok(()),
            None => self.ensure_alias_index(&active).await?,
            Some(_) => {}
        }
        let staging = format!("{active}_{}", Uuid::new_v4().simple());
        let pointer = AliasPointer {
            id: POINTER_ID.into(),
            target: target.into(),
        };
        let stage_task = self
            .client
            .index(&staging)
            .add_documents(&[pointer], Some("id"))
            .await
            .map_err(map_engine_error)?;
        self.wait_for_task(&staging, stage_task).await?;
        let swap_task = self
            .client
            .swap_indexes([&SwapIndexes {
                indexes: (active.clone(), staging.clone()),
            }])
            .await
            .map_err(map_engine_error)?;
        // Keep the staged pointer if completion is unknown, since the swap may still be queued.
        self.wait_for_task(&active, swap_task).await?;
        if self.remove_alias_stage(&staging).await.is_err() {
            tracing::warn!("could not clean up Meilisearch alias staging index");
        }
        tracing::debug!(engine = "meilisearch", "search alias target published");
        Ok(())
    }

    /// Creates the stable metadata UID before the first swap, including concurrent creation.
    async fn ensure_alias_index(&self, active: &str) -> SearchResult<()> {
        let task = self
            .client
            .create_index(active, Some("id"))
            .await
            .map_err(map_engine_error)?;
        match self.wait_for_task(active, task).await {
            Ok(()) | Err(SearchError::IndexAlreadyExistsError(_)) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// Deletes staging metadata only after the pointer switch is confirmed.
    async fn remove_alias_stage(&self, staging: &str) -> SearchResult<()> {
        let task = self
            .client
            .delete_index(staging)
            .await
            .map_err(map_engine_error)?;
        self.wait_for_task(staging, task).await
    }

    /// Uses the published target when the caller supplied an alias.
    pub(super) async fn resolve_index(&self, name: &str) -> SearchResult<Index> {
        let target = self.read_alias(name).await?;
        Ok(self.client.index(target.as_deref().unwrap_or(name)))
    }
}
