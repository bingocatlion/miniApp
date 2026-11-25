//! Builds a replacement physical index while the published index remains available.

use std::{future::Future, sync::Arc, time::Duration};

use mp_infra::cache::{CacheClient, CacheConnection, CacheOperationError};
use tokio::runtime::Handle;
use uuid::Uuid;

use crate::{
    config::{SearchSelectConfig, SEARCH_MIN_RETIRED_INDEX_HOURS},
    repository::RepositoryError,
    search::{
        client::SearchClient,
        delivery,
        error::{SearchError, SearchResult},
        plan::{self, Plan},
        projection,
        queue::{self, PendingProjection, MAX_SEARCH_BATCH},
        schema::projection_schema,
    },
    search_index::IndexKind,
    worker::{WorkerCtx, WorkerError},
};

pub(super) const ENGINE_TIMEOUT: Duration = Duration::from_secs(18);

#[derive(Clone)]
struct Staging {
    tenant: Uuid,
    kind: IndexKind,
    alias: String,
    physical: String,
    generation: u64,
}

/// Builds an unpublished generation from the PostgreSQL source and outbox.
pub struct SearchRebuilder {
    pub(super) engine: Arc<SearchClient>,
    redis: CacheClient,
    pub(super) prefix: String,
    pub(super) locales: Arc<[String]>,
    pub(super) retirement_hours: i32,
}

impl SearchRebuilder {
    /// Creates a builder for the selected engine and tenant index namespace.
    pub fn new(
        engine: Arc<SearchClient>,
        redis: CacheClient,
        prefix: String,
        locales: Vec<String>,
    ) -> Self {
        Self {
            engine,
            redis,
            prefix,
            locales: locales.into(),
            retirement_hours: SEARCH_MIN_RETIRED_INDEX_HOURS,
        }
    }

    /// Applies the configured rollback window to subsequent alias cutovers.
    pub fn with_config(mut self, config: &SearchSelectConfig) -> Self {
        self.retirement_hours = config.old_index_retention_hours();
        self
    }

    /// Builds a generation and returns the last complete outbox checkpoint it contains.
    pub async fn prepare(
        &self,
        ctx: &WorkerCtx,
        tenant: Uuid,
        kind: IndexKind,
        generation: u64,
    ) -> Result<i64, WorkerError> {
        if generation == 0 {
            return Err(
                RepositoryError::Validation("rebuild generation must be positive".into()).into(),
            );
        }
        let redis = self.ready_redis().await?;
        let target = Staging {
            tenant,
            kind,
            alias: kind.alias(&self.prefix, tenant),
            physical: kind.physical_name(&self.prefix, tenant, generation),
            generation,
        };
        let result = self.build(ctx, &target, &redis).await;
        if result.is_err() && !ctx.cancel.is_cancelled() {
            let engine = self.engine.clone();
            let target = target.clone();
            if fenced_engine(ctx, move || async move {
                if target.is_unpublished(&engine).await? {
                    match engine.delete_index(&target.physical).await {
                        Ok(()) | Err(SearchError::IndexNotFoundError(_)) => {}
                        Err(error) => return Err(error),
                    }
                }
                Ok(())
            })
            .await
            .is_err()
            {
                tracing::warn!(%tenant, index = kind.as_str(), generation, "staged index cleanup will need retry");
            }
        }
        tracing::debug!(
            %tenant,
            index = kind.as_str(),
            generation,
            checkpoint = result.as_ref().ok(),
            "prepared search rebuild generation"
        );
        result
    }

    /// Checks Redis before creating or mutating a staged index.
    pub(super) async fn ready_redis(&self) -> Result<CacheConnection, WorkerError> {
        let connection = tokio::time::timeout(ENGINE_TIMEOUT, async {
            let mut connection = self.redis.connect().await?;
            connection.ping().await?;
            Ok::<_, CacheOperationError>(connection)
        })
        .await;
        match connection {
            Ok(Ok(conn)) => Ok(conn),
            _ => Err(WorkerError::Other(
                "search rebuild tombstone storage unavailable".into(),
            )),
        }
    }

    /// Creates a clean replacement, streams source pages, then replays a stable outbox range.
    async fn build(
        &self,
        ctx: &WorkerCtx,
        target: &Staging,
        redis: &CacheConnection,
    ) -> Result<i64, WorkerError> {
        let schema = projection_schema(
            target.kind,
            &self.prefix,
            target.tenant,
            target.generation,
            &self.locales,
        )
        .map_err(engine_error)?;
        let engine = self.engine.clone();
        let requested = target.clone();
        fenced_engine(ctx, move || async move {
            if !requested.is_unpublished(&engine).await? {
                return Err(SearchError::InvalidSchemaError(
                    "rebuild generation must be newer than the current index".into(),
                ));
            }
            match engine.create_index(&schema).await {
                Err(SearchError::IndexAlreadyExistsError(_)) => {
                    engine.delete_index(&schema.name).await?;
                    engine.create_index(&schema).await
                }
                result => result,
            }
        })
        .await?;

        let start = ctx.tx_blocking(queue::rebuild_checkpoint).await?;
        self.scan_source(ctx, target, redis).await?;
        let high = ctx.tx_blocking(queue::rebuild_checkpoint).await?;
        self.replay(ctx, target, redis, start, high).await?;
        Ok(high)
    }

    /// Scans the selected tenant and projects its source rows in UUID order.
    async fn scan_source(
        &self,
        ctx: &WorkerCtx,
        target: &Staging,
        redis: &CacheConnection,
    ) -> Result<(), WorkerError> {
        let mut after = None;
        let (tenant, kind) = (target.tenant, target.kind);
        loop {
            let locales = self.locales.clone();
            let page = ctx
                .tx_blocking(move |conn| {
                    let keys = projection::rebuild_keys(
                        conn,
                        tenant,
                        kind,
                        after,
                        MAX_SEARCH_BATCH as i32,
                    )?;
                    let Some(last) = keys.last().map(|key| key.doc_id) else {
                        return Ok(None);
                    };
                    let rows = keys
                        .into_iter()
                        .map(|key| PendingProjection {
                            id: 0,
                            tenant_id: tenant,
                            index: kind.as_str().into(),
                            doc_id: key.doc_id.to_string(),
                            op: if key.deleted { "delete" } else { "upsert" }.into(),
                            generation: key.generation,
                        })
                        .collect::<Vec<_>>();
                    Ok(Some((last, plan::build(conn, &rows, &locales)?)))
                })
                .await?;
            let Some((last, page)) = page else {
                return Ok(());
            };
            self.deliver(ctx, target, redis, page).await?;
            after = Some(last);
        }
    }

    /// Replays processed and pending intents within a completed checkpoint.
    async fn replay(
        &self,
        ctx: &WorkerCtx,
        target: &Staging,
        redis: &CacheConnection,
        mut after: i64,
        through: i64,
    ) -> Result<(), WorkerError> {
        let (tenant, kind) = (target.tenant, target.kind);
        while after < through {
            let locales = self.locales.clone();
            let page = ctx
                .tx_blocking(move |conn| {
                    let rows = queue::rebuild_changes(conn, tenant, kind, after, through)?;
                    rows.last()
                        .map(|last| Ok((last.id, plan::build(conn, &rows, &locales)?)))
                        .transpose()
                })
                .await?;
            let Some((last, page)) = page else {
                break;
            };
            self.deliver(ctx, target, redis, page).await?;
            after = last;
        }
        Ok(())
    }

    /// Fences one external mutation page against loss of the rebuild lease.
    async fn deliver(
        &self,
        ctx: &WorkerCtx,
        target: &Staging,
        redis: &CacheConnection,
        page: Plan,
    ) -> Result<(), WorkerError> {
        let engine = self.engine.clone();
        let target = target.clone();
        let redis = redis.clone();
        fenced_engine(ctx, move || async move {
            delivery::deliver_staged(&engine, redis, &target.alias, &target.physical, page).await
        })
        .await
    }
}

impl Staging {
    /// Refuses to replace the current or an earlier retained generation.
    async fn is_unpublished(&self, engine: &SearchClient) -> SearchResult<bool> {
        let current = engine.get_alias(&self.alias).await?;
        let generation = current
            .as_deref()
            .map(|name| delivery::alias_generation(&self.alias, name))
            .transpose()?;
        Ok(generation.is_none_or(|current| current < self.generation))
    }
}

/// Runs bounded engine I/O while the PostgreSQL lease fence remains held.
async fn fenced_engine<T, F, Fut>(ctx: &WorkerCtx, operation: F) -> Result<T, WorkerError>
where
    T: Send + 'static,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = SearchResult<T>>,
{
    let runtime = Handle::current();
    ctx.tx_blocking(move |_| {
        runtime.block_on(async {
            tokio::time::timeout(ENGINE_TIMEOUT, operation())
                .await
                .map_err(|_| RepositoryError::Query("search rebuild engine timeout".into()))?
                .map_err(engine_error)
        })
    })
    .await
}

/// Reports engine failures as a worker repository operation.
pub(super) fn engine_error(error: SearchError) -> RepositoryError {
    RepositoryError::Query(error.to_string())
}
