//! Lease-fenced publication and retirement of search index generations.

use std::{sync::Arc, time::Duration};

use diesel::PgConnection;
use mp_infra::cache::CacheConnection;
use tokio::runtime::Handle;

use crate::{
    repository::RepositoryError,
    search::{
        client::SearchClient,
        delivery,
        error::{SearchError, SearchResult},
        plan, queue,
    },
    worker::{Worker, WorkerCtx, WorkerError},
};

use super::{
    builder::{engine_error, SearchRebuilder, ENGINE_TIMEOUT},
    state::{self, Generation, Request},
};

const ROLLBACK_TIMEOUT: Duration = Duration::from_secs(5);

#[async_trait::async_trait]
impl Worker for SearchRebuilder {
    /// Uses a lease independent from normal search delivery.
    fn name(&self) -> &'static str {
        "search_rebuild"
    }

    /// Uses the restricted search domain role.
    fn domain(&self) -> &'static str {
        "search"
    }

    /// Polls durable requests once per second.
    fn interval(&self) -> Duration {
        Duration::from_secs(1)
    }

    /// Works on one rebuild or retirement at a time.
    fn batch_limit(&self) -> usize {
        1
    }

    /// Reconciles one request or removes one expired physical index.
    async fn tick(&self, ctx: &WorkerCtx) -> Result<usize, WorkerError> {
        if let Some(job) = ctx.tx_blocking(state::next_request).await? {
            let result = self.handle_request(ctx, &job).await;
            if result.is_err() && !ctx.cancel.is_cancelled() {
                let target = job.target;
                if let Err(error) = ctx
                    .tx_blocking(move |conn| state::record_error(conn, &target, "rebuild_failed"))
                    .await
                {
                    tracing::warn!(%error, "could not persist a search rebuild failure");
                }
            }
            return result;
        }
        if let Some(retired) = ctx.tx_blocking(state::next_retirement).await? {
            return self.retire(ctx, retired).await;
        }
        Ok(0)
    }
}

enum Outcome {
    Busy,
    Published,
    NeedsRollback(RepositoryError),
}

impl SearchRebuilder {
    /// Resumes a saved switch or stages a fresh replacement and journals it.
    async fn handle_request(&self, ctx: &WorkerCtx, job: &Request) -> Result<usize, WorkerError> {
        let kind = job.target.kind()?;
        let generation = generation_number(job.target.generation)?;
        let (previous, checkpoint) = match (job.previous, job.checkpoint) {
            (Some(previous), Some(checkpoint)) => (previous, checkpoint),
            (None, None) => {
                let checkpoint = self
                    .prepare(ctx, job.target.tenant_id, kind, generation)
                    .await?;
                let Some(previous) = self.journal(ctx, job.target.clone(), checkpoint).await?
                else {
                    return Ok(0);
                };
                (previous, checkpoint)
            }
            _ => {
                return Err(RepositoryError::Validation(
                    "incomplete search publication journal".into(),
                )
                .into())
            }
        };
        if previous >= job.target.generation || checkpoint < 0 {
            return Err(
                RepositoryError::Validation("invalid search publication journal".into()).into(),
            );
        }
        let publication = Publication {
            engine: self.engine.clone(),
            locales: self.locales.clone(),
            alias: kind.alias(&self.prefix, job.target.tenant_id),
            previous: kind.physical_name(
                &self.prefix,
                job.target.tenant_id,
                generation_number(previous)?,
            ),
            replacement: kind.physical_name(&self.prefix, job.target.tenant_id, generation),
        };
        if job.rollback {
            return restore_alias(ctx, job.target.clone(), publication).await;
        }
        let redis = self.ready_redis().await?;
        let target = job.target.clone();
        let restoring = publication.clone();
        let runtime = Handle::current();
        let retirement_hours = self.retirement_hours;
        let outcome = ctx
            .tx_blocking(move |conn| {
                if !queue::try_scope(conn, target.tenant_id, kind)? {
                    return Ok(Outcome::Busy);
                }
                let mut confirmed = false;
                let result = runtime.block_on(async {
                    tokio::time::timeout(
                        ENGINE_TIMEOUT,
                        publication.apply(conn, &target, &redis, checkpoint, &mut confirmed),
                    )
                    .await
                    .map_err(|_| RepositoryError::Query("search publication timed out".into()))?
                });
                match result {
                    Ok(watermark) => {
                        state::finish(conn, &target, previous, watermark, retirement_hours)?;
                        Ok(Outcome::Published)
                    }
                    Err(error) if confirmed => {
                        state::start_rollback(conn, &target)?;
                        Ok(Outcome::NeedsRollback(error))
                    }
                    Err(error) => Err(error),
                }
            })
            .await?;
        match outcome {
            Outcome::Busy => Ok(0),
            Outcome::Published => Ok(1),
            Outcome::NeedsRollback(error) => {
                restore_alias(ctx, job.target.clone(), restoring).await?;
                Err(error.into())
            }
        }
    }

    /// Saves the previous generation and replay checkpoint before touching the live alias.
    async fn journal(
        &self,
        ctx: &WorkerCtx,
        target: Generation,
        checkpoint: i64,
    ) -> Result<Option<i64>, WorkerError> {
        let kind = target.kind()?;
        let alias = kind.alias(&self.prefix, target.tenant_id);
        let engine = self.engine.clone();
        let prefix = self.prefix.clone();
        let locales = self.locales.clone();
        let runtime = Handle::current();
        ctx.tx_blocking(move |conn| {
            if !queue::try_scope(conn, target.tenant_id, kind)? {
                return Ok(None);
            }
            let previous = runtime.block_on(async {
                tokio::time::timeout(ENGINE_TIMEOUT, async {
                    delivery::ensure_alias(
                        &engine,
                        &alias,
                        &prefix,
                        &locales,
                        kind,
                        target.tenant_id,
                    )
                    .await?;
                    let current = engine
                        .get_alias(&alias)
                        .await?
                        .ok_or_else(unexpected_alias)?;
                    delivery::alias_generation(&alias, &current)
                })
                .await
                .map_err(|_| RepositoryError::Query("search publication journal timed out".into()))?
                .map_err(engine_error)
            })?;
            let previous = i64::try_from(previous).map_err(|_| {
                RepositoryError::Validation("invalid current search generation".into())
            })?;
            if previous >= target.generation {
                return Err(engine_error(unexpected_alias()));
            }
            state::save_switch(conn, &target, previous, checkpoint)?;
            Ok(Some(previous))
        })
        .await
    }

    /// Removes an expired retired index only after verifying a later alias is active.
    async fn retire(&self, ctx: &WorkerCtx, target: Generation) -> Result<usize, WorkerError> {
        let kind = target.kind()?;
        let generation = generation_number(target.generation)?;
        let alias = kind.alias(&self.prefix, target.tenant_id);
        let index = kind.physical_name(&self.prefix, target.tenant_id, generation);
        let engine = self.engine.clone();
        let runtime = Handle::current();
        ctx.tx_blocking(move |conn| {
            if !queue::try_scope(conn, target.tenant_id, kind)? {
                return Ok(0);
            }
            runtime.block_on(async {
                tokio::time::timeout(ENGINE_TIMEOUT, async {
                    let current = engine
                        .get_alias(&alias)
                        .await?
                        .ok_or_else(unexpected_alias)?;
                    if delivery::alias_generation(&alias, &current)? <= generation {
                        return Err(unexpected_alias());
                    }
                    delete_if_present(&engine, &index).await
                })
                .await
                .map_err(|_| RepositoryError::Query("search index retirement timed out".into()))?
                .map_err(engine_error)
            })?;
            state::finish_retirement(conn, &target)?;
            Ok(1)
        })
        .await
    }
}

/// Restores the alias under the same fence, even after an ambiguous rollback receipt.
async fn restore_alias(
    ctx: &WorkerCtx,
    target: Generation,
    publication: Publication,
) -> Result<usize, WorkerError> {
    let kind = target.kind()?;
    let runtime = Handle::current();
    ctx.tx_blocking(move |conn| {
        if !queue::try_scope(conn, target.tenant_id, kind)? {
            return Ok(0);
        }
        runtime.block_on(async {
            tokio::time::timeout(ROLLBACK_TIMEOUT, publication.restore())
                .await
                .map_err(|_| {
                    RepositoryError::Query("search publication rollback timed out".into())
                })?
                .map_err(engine_error)
        })?;
        state::rollback(conn, &target)?;
        Ok(1)
    })
    .await
}

#[derive(Clone)]
struct Publication {
    engine: Arc<SearchClient>,
    locales: Arc<[String]>,
    alias: String,
    previous: String,
    replacement: String,
}

impl Publication {
    /// Swaps the alias once and replays all committed writes visible under the delivery fence.
    async fn apply(
        &self,
        conn: &mut PgConnection,
        target: &Generation,
        redis: &CacheConnection,
        mut cursor: i64,
        confirmed: &mut bool,
    ) -> Result<i64, RepositoryError> {
        match self
            .engine
            .get_alias(&self.alias)
            .await
            .map_err(engine_error)?
            .as_deref()
        {
            Some(current) if current == self.previous => {
                if let Err(error) = self.engine.swap_alias(&self.alias, &self.replacement).await {
                    // A missing replacement is definitive. Ambiguous transport failures
                    // retain the journal until the external alias can be reconciled.
                    *confirmed = matches!(error, SearchError::IndexNotFoundError(_));
                    return Err(engine_error(error));
                }
            }
            Some(current) if current == self.replacement => {}
            _ => return Err(engine_error(unexpected_alias())),
        }
        *confirmed = true;
        let high = queue::visible_watermark(conn)?.max(cursor);
        let kind = target.kind()?;
        while cursor < high {
            let rows = queue::rebuild_changes(conn, target.tenant_id, kind, cursor, high)?;
            let Some(last) = rows.last() else {
                break;
            };
            let page = plan::build(conn, &rows, &self.locales)?;
            delivery::deliver_staged(
                &self.engine,
                redis.clone(),
                &self.alias,
                &self.replacement,
                page,
            )
            .await
            .map_err(engine_error)?;
            cursor = last.id;
        }
        Ok(high)
    }

    /// Restores the previous alias before deleting a failed replacement.
    async fn restore(&self) -> SearchResult<()> {
        let current = self.engine.get_alias(&self.alias).await?;
        if current.as_deref() == Some(self.replacement.as_str()) {
            self.engine.swap_alias(&self.alias, &self.previous).await?;
        } else if current.as_deref() != Some(self.previous.as_str()) {
            return Err(unexpected_alias());
        }
        if self.engine.get_alias(&self.alias).await?.as_deref() != Some(self.previous.as_str()) {
            return Err(unexpected_alias());
        }
        delete_if_present(&self.engine, &self.replacement).await
    }
}

/// Rejects negative generations before constructing physical names.
fn generation_number(value: i64) -> Result<u64, RepositoryError> {
    u64::try_from(value)
        .map_err(|_| RepositoryError::Validation("invalid search index generation".into()))
}

/// Returns an alias conflict without joining external alias names to logs.
fn unexpected_alias() -> SearchError {
    SearchError::InvalidSchemaError("search alias disagrees with the publication journal".into())
}

/// Accepts an absent physical index during idempotent cleanup.
async fn delete_if_present(engine: &SearchClient, index: &str) -> SearchResult<()> {
    match engine.delete_index(index).await {
        Ok(()) | Err(SearchError::IndexNotFoundError(_)) => Ok(()),
        Err(error) => Err(error),
    }
}
