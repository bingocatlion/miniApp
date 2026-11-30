//! 计数器 cache 包装层（P5-5-2 / P5-5-3）。
//!
//! 设计目标：
//! - 基础后端先单调推进到段末水位线；
//! - `cache INCR/INCRBY` 只在已租约段内分配序列号；
//! - cache 丢失或进程崩溃后从基础后端 watermark 续租，只跳号不回退。

use std::sync::Arc;

use dashmap::DashMap;
#[cfg(feature = "redis-cache")]
use mp_infra::redis_state::RedisStateClient;

use crate::updates::traits::counters::{
    AccountSeqCounter, DeliverySeqCounter, PtsCounter, QtsCounter, SeqCounter,
};
use crate::updates::types::{UpdatePartitionKey, UpdatesStorageError};

const DEFAULT_COUNTER_SEGMENT_SIZE: i64 = 128;

/// 计数器 cache 抽象。
pub trait CounterCache: Send + Sync {
    /// 原子自增并返回新值。
    fn incr(&self, key: &str) -> Result<i64, UpdatesStorageError>;

    /// 原子增加指定步长并返回新值。
    fn incr_by(&self, key: &str, count: i64) -> Result<i64, UpdatesStorageError>;

    /// 读取当前值；不存在返回 `None`。
    fn get(&self, key: &str) -> Result<Option<i64>, UpdatesStorageError>;

    /// 仅在 key 缺失时初始化；返回初始化后可见的当前值。
    fn init_if_absent(&self, key: &str, initial: i64) -> Result<i64, UpdatesStorageError>;

    /// 单调推进缓存值；返回推进后的当前值。
    fn advance_to(&self, key: &str, target: i64) -> Result<i64, UpdatesStorageError>;
}

/// 可被租约缓存包装的计数器种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CounterKind {
    Pts,
    Seq,
    AccountSeq,
    DeliverySeq,
    Qts,
}

impl CounterKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pts => "pts",
            Self::Seq => "seq",
            Self::AccountSeq => "account_seq",
            Self::DeliverySeq => "delivery_seq",
            Self::Qts => "qts",
        }
    }
}

/// 已落盘的号段租约。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CounterSegment {
    pub start: i64,
    pub end: i64,
}

/// 基础后端号段租约接口。
///
/// 实现必须先把基础后端 watermark 推进到 `end`，再返回 `[start, end]`。
/// 因此 cache 崩溃后重新读取基础后端时最多跳过未使用号段，不会复用旧值。
pub trait CounterSegmentStore: Send + Sync {
    fn lease_segment(
        &self,
        kind: CounterKind,
        key: UpdatePartitionKey,
        requested: i64,
    ) -> Result<CounterSegment, UpdatesStorageError>;

    fn advance_to(
        &self,
        kind: CounterKind,
        key: UpdatePartitionKey,
        target: i64,
    ) -> Result<(), UpdatesStorageError>;

    fn current(
        &self,
        kind: CounterKind,
        key: UpdatePartitionKey,
    ) -> Result<i64, UpdatesStorageError>;
}

/// 由现有五类计数器 trait 组合出的基础后端租约实现。
pub struct FollowStorageCounterSegmentStore {
    pts: Arc<dyn PtsCounter>,
    seq: Arc<dyn SeqCounter>,
    account_seq: Arc<dyn AccountSeqCounter>,
    delivery_seq: Arc<dyn DeliverySeqCounter>,
    qts: Arc<dyn QtsCounter>,
}

impl FollowStorageCounterSegmentStore {
    pub fn new(
        pts: Arc<dyn PtsCounter>,
        seq: Arc<dyn SeqCounter>,
        account_seq: Arc<dyn AccountSeqCounter>,
        delivery_seq: Arc<dyn DeliverySeqCounter>,
        qts: Arc<dyn QtsCounter>,
    ) -> Self {
        Self {
            pts,
            seq,
            account_seq,
            delivery_seq,
            qts,
        }
    }

    fn lease_by_loop(
        current: i64,
        requested: i64,
        mut next: impl FnMut() -> Result<i64, UpdatesStorageError>,
    ) -> Result<CounterSegment, UpdatesStorageError> {
        let mut end = current;
        for _ in 0..requested {
            end = next()?;
        }
        Ok(CounterSegment {
            start: current + 1,
            end,
        })
    }
}

impl CounterSegmentStore for FollowStorageCounterSegmentStore {
    fn lease_segment(
        &self,
        kind: CounterKind,
        key: UpdatePartitionKey,
        requested: i64,
    ) -> Result<CounterSegment, UpdatesStorageError> {
        if requested <= 0 {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "counter segment size must be positive, got {requested}"
            )));
        }
        match kind {
            CounterKind::Pts => {
                let current = self.pts.current_pts(key)?;
                let end = self.pts.advance_pts(key, requested as i32)?;
                Ok(CounterSegment {
                    start: current + 1,
                    end,
                })
            }
            CounterKind::Seq => {
                let current = self.seq.current_seq(key)?;
                Self::lease_by_loop(current, requested, || self.seq.next_seq(key))
            }
            CounterKind::AccountSeq => {
                let current = self.account_seq.current_account_seq(key)?;
                Self::lease_by_loop(current, requested, || {
                    self.account_seq.next_account_seq(key)
                })
            }
            CounterKind::DeliverySeq => {
                let end = self.delivery_seq.advance_delivery_seq(key, requested)?;
                let start = end
                    .checked_sub(requested - 1)
                    .filter(|start| *start > 0)
                    .ok_or_else(|| {
                        UpdatesStorageError::QueryFailed("invalid delivery sequence segment".into())
                    })?;
                Ok(CounterSegment { start, end })
            }
            CounterKind::Qts => {
                let current = self.qts.current_qts(key)?;
                let end = self.qts.advance_qts(key, requested as i32)?;
                Ok(CounterSegment {
                    start: current + 1,
                    end,
                })
            }
        }
    }

    fn advance_to(
        &self,
        kind: CounterKind,
        key: UpdatePartitionKey,
        target: i64,
    ) -> Result<(), UpdatesStorageError> {
        match kind {
            CounterKind::Pts => self.pts.advance_pts_to(key, target),
            CounterKind::Seq => {
                let mut current = self.seq.current_seq(key)?;
                while current < target {
                    current = self.seq.next_seq(key)?;
                }
                Ok(())
            }
            CounterKind::AccountSeq => {
                let mut current = self.account_seq.current_account_seq(key)?;
                while current < target {
                    current = self.account_seq.next_account_seq(key)?;
                }
                Ok(())
            }
            CounterKind::DeliverySeq => {
                let mut current = self.delivery_seq.current_delivery_seq(key)?;
                while current < target {
                    current = self.delivery_seq.next_delivery_seq(key)?;
                }
                Ok(())
            }
            CounterKind::Qts => self.qts.advance_qts_to(key, target),
        }
    }

    fn current(
        &self,
        kind: CounterKind,
        key: UpdatePartitionKey,
    ) -> Result<i64, UpdatesStorageError> {
        match kind {
            CounterKind::Pts => self.pts.current_pts(key),
            CounterKind::Seq => self.seq.current_seq(key),
            CounterKind::AccountSeq => self.account_seq.current_account_seq(key),
            CounterKind::DeliverySeq => self.delivery_seq.current_delivery_seq(key),
            CounterKind::Qts => self.qts.current_qts(key),
        }
    }
}

/// 内存计数器 cache。
#[derive(Debug, Default)]
pub struct InMemoryCounterCache {
    values: DashMap<String, i64>,
}

impl InMemoryCounterCache {
    pub fn new() -> Self {
        Self::default()
    }
}

impl CounterCache for InMemoryCounterCache {
    fn incr(&self, key: &str) -> Result<i64, UpdatesStorageError> {
        self.incr_by(key, 1)
    }

    fn incr_by(&self, key: &str, count: i64) -> Result<i64, UpdatesStorageError> {
        if count <= 0 {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "counter cache increment must be positive, got {count}"
            )));
        }
        let mut entry = self.values.entry(key.to_owned()).or_insert(0);
        *entry = entry.checked_add(count).ok_or_else(|| {
            UpdatesStorageError::QueryFailed("counter cache increment overflow".into())
        })?;
        Ok(*entry)
    }

    fn get(&self, key: &str) -> Result<Option<i64>, UpdatesStorageError> {
        Ok(self.values.get(key).map(|value| *value))
    }

    fn init_if_absent(&self, key: &str, initial: i64) -> Result<i64, UpdatesStorageError> {
        let entry = self.values.entry(key.to_owned()).or_insert(initial);
        Ok(*entry)
    }

    fn advance_to(&self, key: &str, target: i64) -> Result<i64, UpdatesStorageError> {
        let mut entry = self.values.entry(key.to_owned()).or_insert(target);
        if target > *entry {
            *entry = target;
        }
        Ok(*entry)
    }
}

/// Redis 计数器 cache（`redis-cache` feature）。
#[cfg(feature = "redis-cache")]
#[derive(Debug, Clone)]
pub struct RedisCounterCache {
    client: RedisStateClient,
    key_prefix: String,
}

#[cfg(feature = "redis-cache")]
impl RedisCounterCache {
    /// 使用 Redis URL 和 key 前缀构建缓存。
    pub fn new(redis_url: &str, key_prefix: impl Into<String>) -> Result<Self, String> {
        let client = RedisStateClient::open(redis_url)
            .map_err(|err| format!("create redis client failed: {err}"))?;
        Ok(Self::with_client(client, key_prefix))
    }

    /// 使用已有 Redis client 构建缓存。
    pub fn with_client(client: RedisStateClient, key_prefix: impl Into<String>) -> Self {
        Self {
            client,
            key_prefix: key_prefix.into(),
        }
    }

    fn prefixed_key(&self, key: &str) -> String {
        format!("{}:{key}", self.key_prefix)
    }
}

#[cfg(feature = "redis-cache")]
impl CounterCache for RedisCounterCache {
    fn incr(&self, key: &str) -> Result<i64, UpdatesStorageError> {
        self.incr_by(key, 1)
    }

    fn incr_by(&self, key: &str, count: i64) -> Result<i64, UpdatesStorageError> {
        if count <= 0 {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "redis INCRBY count must be positive, got {count}"
            )));
        }
        let redis_key = self.prefixed_key(key);
        let mut conn = self.client.connect().map_err(|error| {
            UpdatesStorageError::ConnectionPool(format!("redis get_connection failed: {error}"))
        })?;
        conn.increment(&redis_key, count).map_err(|error| {
            UpdatesStorageError::QueryFailed(format!("redis INCRBY failed: {error}"))
        })
    }

    fn get(&self, key: &str) -> Result<Option<i64>, UpdatesStorageError> {
        let redis_key = self.prefixed_key(key);
        let mut conn = self.client.connect().map_err(|error| {
            UpdatesStorageError::ConnectionPool(format!("redis get_connection failed: {error}"))
        })?;
        conn.get_integer(&redis_key)
            .map_err(|error| UpdatesStorageError::QueryFailed(format!("redis GET failed: {error}")))
    }

    fn init_if_absent(&self, key: &str, initial: i64) -> Result<i64, UpdatesStorageError> {
        let redis_key = self.prefixed_key(key);
        let mut conn = self.client.connect().map_err(|error| {
            UpdatesStorageError::ConnectionPool(format!("redis get_connection failed: {error}"))
        })?;
        let inserted = conn.init_integer(&redis_key, initial).map_err(|error| {
            UpdatesStorageError::QueryFailed(format!("redis SETNX failed: {error}"))
        })?;
        if inserted {
            return Ok(initial);
        }
        let current = conn.get_integer(&redis_key).map_err(|error| {
            UpdatesStorageError::QueryFailed(format!("redis GET failed after SETNX: {error}"))
        })?;
        Ok(current.unwrap_or(initial))
    }

    fn advance_to(&self, key: &str, target: i64) -> Result<i64, UpdatesStorageError> {
        let redis_key = self.prefixed_key(key);
        let mut conn = self.client.connect().map_err(|error| {
            UpdatesStorageError::ConnectionPool(format!("redis get_connection failed: {error}"))
        })?;
        conn.advance_integer(&redis_key, target).map_err(|error| {
            UpdatesStorageError::QueryFailed(format!("redis advance_to failed: {error}"))
        })
    }
}

fn build_counter_cache_key(prefix: &str, key: UpdatePartitionKey, counter_name: &str) -> String {
    format!("{prefix}:{}:{counter_name}", key.to_db_key())
}

fn build_counter_limit_key(prefix: &str, key: UpdatePartitionKey, counter_name: &str) -> String {
    format!("{prefix}:{}:{counter_name}:limit", key.to_db_key())
}

fn normalize_segment_size(segment_size: i64) -> i64 {
    segment_size.max(1)
}

fn allocate_from_segment(
    cache: &dyn CounterCache,
    segment_store: &dyn CounterSegmentStore,
    key_prefix: &str,
    kind: CounterKind,
    key: UpdatePartitionKey,
    count: i64,
    segment_size: i64,
) -> Result<i64, UpdatesStorageError> {
    if count <= 0 {
        return Err(UpdatesStorageError::QueryFailed(format!(
            "{} count must be positive, got {count}",
            kind.as_str()
        )));
    }
    let cache_key = build_counter_cache_key(key_prefix, key, kind.as_str());
    let limit_key = build_counter_limit_key(key_prefix, key, kind.as_str());
    let mut current = match cache.get(&cache_key) {
        Err(error) => {
            return allocate_durable_segment(segment_store, kind, key, count, segment_size, error)
        }
        Ok(Some(current)) => current,
        Ok(None) => segment_store.current(kind, key)?,
    };
    let mut limit = match cache.get(&limit_key) {
        Err(error) => {
            return allocate_durable_segment(segment_store, kind, key, count, segment_size, error)
        }
        Ok(limit) => limit.unwrap_or(current),
    };
    let target = current.checked_add(count).ok_or_else(|| {
        UpdatesStorageError::QueryFailed(format!("{} counter overflow", kind.as_str()))
    })?;
    if target > limit {
        let requested = normalize_segment_size(segment_size).max(count);
        let segment = segment_store.lease_segment(kind, key, requested)?;
        let expected_start = current.saturating_add(1);
        if segment.start < expected_start {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "{} segment lease moved backward: current={current}, start={}, end={}",
                kind.as_str(),
                segment.start,
                segment.end
            )));
        }
        current = segment.start - 1;
        limit = segment.end;
        if let Err(error) = cache.advance_to(&cache_key, current) {
            return allocate_durable_segment(segment_store, kind, key, count, segment_size, error);
        }
        if let Err(error) = cache.advance_to(&limit_key, limit) {
            return allocate_durable_segment(segment_store, kind, key, count, segment_size, error);
        }
    }
    let next = match cache.incr_by(&cache_key, count) {
        Ok(next) => next,
        Err(error) => {
            return allocate_durable_segment(segment_store, kind, key, count, segment_size, error)
        }
    };
    if next > limit {
        return Err(UpdatesStorageError::QueryFailed(format!(
            "{} segment overflow: allocated={next}, limit={limit}",
            kind.as_str()
        )));
    }
    Ok(next)
}

fn allocate_durable_segment(
    segment_store: &dyn CounterSegmentStore,
    kind: CounterKind,
    key: UpdatePartitionKey,
    count: i64,
    segment_size: i64,
    error: UpdatesStorageError,
) -> Result<i64, UpdatesStorageError> {
    tracing::warn!(
        target: "updates.counter_cache",
        ?kind,
        ?key,
        count,
        cache_error = %error,
        "counter cache unavailable; falling back to durable segment allocation"
    );
    let requested = normalize_segment_size(segment_size).max(count);
    let segment = segment_store.lease_segment(kind, key, requested)?;
    let allocated = segment.start.checked_add(count - 1).ok_or_else(|| {
        UpdatesStorageError::QueryFailed(format!("{} fallback segment overflow", kind.as_str()))
    })?;
    if allocated > segment.end {
        return Err(UpdatesStorageError::QueryFailed(format!(
            "{} fallback segment too small: allocated={allocated}, end={}",
            kind.as_str(),
            segment.end
        )));
    }
    Ok(allocated)
}

fn current_or_load_segmented(
    cache: &dyn CounterCache,
    segment_store: &dyn CounterSegmentStore,
    key_prefix: &str,
    kind: CounterKind,
    key: UpdatePartitionKey,
) -> Result<i64, UpdatesStorageError> {
    let cache_key = build_counter_cache_key(key_prefix, key, kind.as_str());
    if let Some(current) = cache.get(&cache_key)? {
        return Ok(current);
    }
    let current = segment_store.current(kind, key)?;
    cache.init_if_absent(&cache_key, current)
}

fn advance_segmented_to(
    cache: &dyn CounterCache,
    segment_store: &dyn CounterSegmentStore,
    key_prefix: &str,
    kind: CounterKind,
    key: UpdatePartitionKey,
    target: i64,
) -> Result<(), UpdatesStorageError> {
    segment_store.advance_to(kind, key, target)?;
    let cache_key = build_counter_cache_key(key_prefix, key, kind.as_str());
    let limit_key = build_counter_limit_key(key_prefix, key, kind.as_str());
    cache.advance_to(&cache_key, target)?;
    cache.advance_to(&limit_key, target)?;
    Ok(())
}

/// PTS cache 包装计数器。
pub struct CachedPtsCounter {
    cache: Arc<dyn CounterCache>,
    base: Arc<dyn PtsCounter>,
    segment_store: Arc<dyn CounterSegmentStore>,
    key_prefix: String,
    segment_size: i64,
}

impl CachedPtsCounter {
    pub fn new(
        cache: Arc<dyn CounterCache>,
        base: Arc<dyn PtsCounter>,
        segment_store: Arc<dyn CounterSegmentStore>,
        key_prefix: impl Into<String>,
    ) -> Self {
        Self {
            cache,
            base,
            segment_store,
            key_prefix: key_prefix.into(),
            segment_size: DEFAULT_COUNTER_SEGMENT_SIZE,
        }
    }

    pub fn with_segment_size(mut self, segment_size: i64) -> Self {
        self.segment_size = normalize_segment_size(segment_size);
        self
    }

    fn current_or_load(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        current_or_load_segmented(
            self.cache.as_ref(),
            self.segment_store.as_ref(),
            self.key_prefix.as_str(),
            CounterKind::Pts,
            key,
        )
    }
}

impl PtsCounter for CachedPtsCounter {
    fn next_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        allocate_from_segment(
            self.cache.as_ref(),
            self.segment_store.as_ref(),
            self.key_prefix.as_str(),
            CounterKind::Pts,
            key,
            1,
            self.segment_size,
        )
    }

    fn current_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_or_load(key)
    }

    fn advance_pts(&self, key: UpdatePartitionKey, count: i32) -> Result<i64, UpdatesStorageError> {
        allocate_from_segment(
            self.cache.as_ref(),
            self.segment_store.as_ref(),
            self.key_prefix.as_str(),
            CounterKind::Pts,
            key,
            count as i64,
            self.segment_size,
        )
    }

    fn advance_pts_to(
        &self,
        key: UpdatePartitionKey,
        target_pts: i64,
    ) -> Result<(), UpdatesStorageError> {
        advance_segmented_to(
            self.cache.as_ref(),
            self.segment_store.as_ref(),
            self.key_prefix.as_str(),
            CounterKind::Pts,
            key,
            target_pts,
        )
    }

    fn reset_pts(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        let cache_key = build_counter_cache_key(self.key_prefix.as_str(), key, "pts");
        let limit_key = build_counter_limit_key(self.key_prefix.as_str(), key, "pts");
        self.cache.init_if_absent(&cache_key, 0)?;
        self.cache.init_if_absent(&limit_key, 0)?;
        self.base.reset_pts(key)
    }

    fn get_deleted_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.base.get_deleted_pts(key)
    }

    fn set_deleted_pts(
        &self,
        key: UpdatePartitionKey,
        pts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.base.set_deleted_pts(key, pts)
    }
}

/// SEQ cache 包装计数器。
pub struct CachedSeqCounter {
    cache: Arc<dyn CounterCache>,
    base: Arc<dyn SeqCounter>,
    segment_store: Arc<dyn CounterSegmentStore>,
    key_prefix: String,
    segment_size: i64,
}

impl CachedSeqCounter {
    pub fn new(
        cache: Arc<dyn CounterCache>,
        base: Arc<dyn SeqCounter>,
        segment_store: Arc<dyn CounterSegmentStore>,
        key_prefix: impl Into<String>,
    ) -> Self {
        Self {
            cache,
            base,
            segment_store,
            key_prefix: key_prefix.into(),
            segment_size: DEFAULT_COUNTER_SEGMENT_SIZE,
        }
    }

    pub fn with_segment_size(mut self, segment_size: i64) -> Self {
        self.segment_size = normalize_segment_size(segment_size);
        self
    }

    fn current_or_load(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        current_or_load_segmented(
            self.cache.as_ref(),
            self.segment_store.as_ref(),
            self.key_prefix.as_str(),
            CounterKind::Seq,
            key,
        )
    }
}

impl SeqCounter for CachedSeqCounter {
    fn next_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        allocate_from_segment(
            self.cache.as_ref(),
            self.segment_store.as_ref(),
            self.key_prefix.as_str(),
            CounterKind::Seq,
            key,
            1,
            self.segment_size,
        )
    }

    fn current_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_or_load(key)
    }

    fn reset_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        let cache_key = build_counter_cache_key(self.key_prefix.as_str(), key, "seq");
        let limit_key = build_counter_limit_key(self.key_prefix.as_str(), key, "seq");
        self.cache.init_if_absent(&cache_key, 0)?;
        self.cache.init_if_absent(&limit_key, 0)?;
        self.base.reset_seq(key)
    }
}

/// AccountSeq cache 包装计数器。
pub struct CachedAccountSeqCounter {
    cache: Arc<dyn CounterCache>,
    base: Arc<dyn AccountSeqCounter>,
    segment_store: Arc<dyn CounterSegmentStore>,
    key_prefix: String,
    segment_size: i64,
}

impl CachedAccountSeqCounter {
    pub fn new(
        cache: Arc<dyn CounterCache>,
        base: Arc<dyn AccountSeqCounter>,
        segment_store: Arc<dyn CounterSegmentStore>,
        key_prefix: impl Into<String>,
    ) -> Self {
        Self {
            cache,
            base,
            segment_store,
            key_prefix: key_prefix.into(),
            segment_size: DEFAULT_COUNTER_SEGMENT_SIZE,
        }
    }

    pub fn with_segment_size(mut self, segment_size: i64) -> Self {
        self.segment_size = normalize_segment_size(segment_size);
        self
    }

    fn current_or_load(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        current_or_load_segmented(
            self.cache.as_ref(),
            self.segment_store.as_ref(),
            self.key_prefix.as_str(),
            CounterKind::AccountSeq,
            key,
        )
    }
}

impl AccountSeqCounter for CachedAccountSeqCounter {
    fn next_account_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        allocate_from_segment(
            self.cache.as_ref(),
            self.segment_store.as_ref(),
            self.key_prefix.as_str(),
            CounterKind::AccountSeq,
            key,
            1,
            self.segment_size,
        )
    }

    fn current_account_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_or_load(key)
    }

    fn reset_account_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        let cache_key = build_counter_cache_key(self.key_prefix.as_str(), key, "account_seq");
        let limit_key = build_counter_limit_key(self.key_prefix.as_str(), key, "account_seq");
        self.cache.init_if_absent(&cache_key, 0)?;
        self.cache.init_if_absent(&limit_key, 0)?;
        self.base.reset_account_seq(key)
    }
}

/// DeliverySeq cache 包装计数器。
pub struct CachedDeliverySeqCounter {
    cache: Arc<dyn CounterCache>,
    base: Arc<dyn DeliverySeqCounter>,
    segment_store: Arc<dyn CounterSegmentStore>,
    key_prefix: String,
    segment_size: i64,
}

impl CachedDeliverySeqCounter {
    pub fn new(
        cache: Arc<dyn CounterCache>,
        base: Arc<dyn DeliverySeqCounter>,
        segment_store: Arc<dyn CounterSegmentStore>,
        key_prefix: impl Into<String>,
    ) -> Self {
        Self {
            cache,
            base,
            segment_store,
            key_prefix: key_prefix.into(),
            segment_size: DEFAULT_COUNTER_SEGMENT_SIZE,
        }
    }

    pub fn with_segment_size(mut self, segment_size: i64) -> Self {
        self.segment_size = normalize_segment_size(segment_size);
        self
    }

    fn current_or_load(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        current_or_load_segmented(
            self.cache.as_ref(),
            self.segment_store.as_ref(),
            self.key_prefix.as_str(),
            CounterKind::DeliverySeq,
            key,
        )
    }
}

impl DeliverySeqCounter for CachedDeliverySeqCounter {
    fn next_delivery_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.advance_delivery_seq(key, 1)
    }

    fn advance_delivery_seq(
        &self,
        key: UpdatePartitionKey,
        count: i64,
    ) -> Result<i64, UpdatesStorageError> {
        allocate_from_segment(
            self.cache.as_ref(),
            self.segment_store.as_ref(),
            self.key_prefix.as_str(),
            CounterKind::DeliverySeq,
            key,
            count,
            self.segment_size,
        )
    }

    fn current_delivery_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_or_load(key)
    }

    fn reset_delivery_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        let cache_key = build_counter_cache_key(self.key_prefix.as_str(), key, "delivery_seq");
        let limit_key = build_counter_limit_key(self.key_prefix.as_str(), key, "delivery_seq");
        self.cache.init_if_absent(&cache_key, 0)?;
        self.cache.init_if_absent(&limit_key, 0)?;
        self.base.reset_delivery_seq(key)
    }
}

/// QTS cache 包装计数器。
pub struct CachedQtsCounter {
    cache: Arc<dyn CounterCache>,
    base: Arc<dyn QtsCounter>,
    segment_store: Arc<dyn CounterSegmentStore>,
    key_prefix: String,
    segment_size: i64,
}

impl CachedQtsCounter {
    pub fn new(
        cache: Arc<dyn CounterCache>,
        base: Arc<dyn QtsCounter>,
        segment_store: Arc<dyn CounterSegmentStore>,
        key_prefix: impl Into<String>,
    ) -> Self {
        Self {
            cache,
            base,
            segment_store,
            key_prefix: key_prefix.into(),
            segment_size: DEFAULT_COUNTER_SEGMENT_SIZE,
        }
    }

    pub fn with_segment_size(mut self, segment_size: i64) -> Self {
        self.segment_size = normalize_segment_size(segment_size);
        self
    }

    fn current_or_load(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        current_or_load_segmented(
            self.cache.as_ref(),
            self.segment_store.as_ref(),
            self.key_prefix.as_str(),
            CounterKind::Qts,
            key,
        )
    }
}

impl QtsCounter for CachedQtsCounter {
    fn next_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        allocate_from_segment(
            self.cache.as_ref(),
            self.segment_store.as_ref(),
            self.key_prefix.as_str(),
            CounterKind::Qts,
            key,
            1,
            self.segment_size,
        )
    }

    fn current_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_or_load(key)
    }

    fn advance_qts(&self, key: UpdatePartitionKey, count: i32) -> Result<i64, UpdatesStorageError> {
        allocate_from_segment(
            self.cache.as_ref(),
            self.segment_store.as_ref(),
            self.key_prefix.as_str(),
            CounterKind::Qts,
            key,
            count as i64,
            self.segment_size,
        )
    }

    fn advance_qts_to(
        &self,
        key: UpdatePartitionKey,
        target_qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        advance_segmented_to(
            self.cache.as_ref(),
            self.segment_store.as_ref(),
            self.key_prefix.as_str(),
            CounterKind::Qts,
            key,
            target_qts,
        )
    }

    fn reset_qts(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        let cache_key = build_counter_cache_key(self.key_prefix.as_str(), key, "qts");
        let limit_key = build_counter_limit_key(self.key_prefix.as_str(), key, "qts");
        self.cache.init_if_absent(&cache_key, 0)?;
        self.cache.init_if_absent(&limit_key, 0)?;
        self.base.reset_qts(key)
    }

    fn update_confirmed_qts(
        &self,
        key: UpdatePartitionKey,
        qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.base.update_confirmed_qts(key, qts)
    }

    fn get_confirmed_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.base.get_confirmed_qts(key)
    }

    fn get_deleted_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.base.get_deleted_qts(key)
    }

    fn set_deleted_qts(
        &self,
        key: UpdatePartitionKey,
        qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.base.set_deleted_qts(key, qts)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

    use super::*;

    #[derive(Debug, Default)]
    struct MockPtsBase {
        value: AtomicI64,
        current_calls: AtomicUsize,
    }

    impl MockPtsBase {
        fn new(current: i64) -> Self {
            Self {
                value: AtomicI64::new(current),
                current_calls: AtomicUsize::new(0),
            }
        }

        fn calls(&self) -> usize {
            self.current_calls.load(Ordering::SeqCst)
        }
    }

    impl PtsCounter for MockPtsBase {
        fn next_pts(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.fetch_add(1, Ordering::SeqCst) + 1)
        }

        fn current_pts(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            self.current_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.value.load(Ordering::SeqCst))
        }

        fn advance_pts(
            &self,
            _key: UpdatePartitionKey,
            count: i32,
        ) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.fetch_add(count as i64, Ordering::SeqCst) + count as i64)
        }

        fn advance_pts_to(
            &self,
            _key: UpdatePartitionKey,
            target_pts: i64,
        ) -> Result<(), UpdatesStorageError> {
            let mut current = self.value.load(Ordering::SeqCst);
            while target_pts > current {
                match self.value.compare_exchange(
                    current,
                    target_pts,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                ) {
                    Ok(_) => break,
                    Err(next) => current = next,
                }
            }
            Ok(())
        }

        fn reset_pts(&self, _key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
            Ok(())
        }
        fn get_deleted_pts(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(0)
        }
        fn set_deleted_pts(
            &self,
            _key: UpdatePartitionKey,
            _pts: i64,
        ) -> Result<(), UpdatesStorageError> {
            Ok(())
        }
    }

    #[derive(Debug, Default)]
    struct MockSeqBase {
        value: AtomicI64,
        current_calls: AtomicUsize,
    }

    impl MockSeqBase {
        fn new(current: i64) -> Self {
            Self {
                value: AtomicI64::new(current),
                current_calls: AtomicUsize::new(0),
            }
        }

        fn calls(&self) -> usize {
            self.current_calls.load(Ordering::SeqCst)
        }
    }

    impl SeqCounter for MockSeqBase {
        fn next_seq(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.fetch_add(1, Ordering::SeqCst) + 1)
        }

        fn current_seq(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            self.current_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.value.load(Ordering::SeqCst))
        }

        fn reset_seq(&self, _key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
            Ok(())
        }
    }

    impl AccountSeqCounter for MockSeqBase {
        fn next_account_seq(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.fetch_add(1, Ordering::SeqCst) + 1)
        }

        fn current_account_seq(
            &self,
            _key: UpdatePartitionKey,
        ) -> Result<i64, UpdatesStorageError> {
            self.current_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.value.load(Ordering::SeqCst))
        }

        fn reset_account_seq(&self, _key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
            Ok(())
        }
    }

    impl DeliverySeqCounter for MockSeqBase {
        fn next_delivery_seq(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.fetch_add(1, Ordering::SeqCst) + 1)
        }

        fn current_delivery_seq(
            &self,
            _key: UpdatePartitionKey,
        ) -> Result<i64, UpdatesStorageError> {
            self.current_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.value.load(Ordering::SeqCst))
        }

        fn reset_delivery_seq(&self, _key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
            Ok(())
        }
    }

    #[derive(Debug, Default)]
    struct MockQtsBase {
        value: AtomicI64,
        current_calls: AtomicUsize,
    }

    impl MockQtsBase {
        fn new(current: i64) -> Self {
            Self {
                value: AtomicI64::new(current),
                current_calls: AtomicUsize::new(0),
            }
        }

        fn calls(&self) -> usize {
            self.current_calls.load(Ordering::SeqCst)
        }
    }

    impl QtsCounter for MockQtsBase {
        fn next_qts(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.fetch_add(1, Ordering::SeqCst) + 1)
        }

        fn current_qts(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            self.current_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.value.load(Ordering::SeqCst))
        }

        fn reset_qts(&self, _key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
            Ok(())
        }
        fn advance_qts(
            &self,
            _key: UpdatePartitionKey,
            count: i32,
        ) -> Result<i64, UpdatesStorageError> {
            Ok(self.value.fetch_add(count as i64, Ordering::SeqCst) + count as i64)
        }
        fn advance_qts_to(
            &self,
            _key: UpdatePartitionKey,
            target_qts: i64,
        ) -> Result<(), UpdatesStorageError> {
            let mut current = self.value.load(Ordering::SeqCst);
            while target_qts > current {
                match self.value.compare_exchange(
                    current,
                    target_qts,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                ) {
                    Ok(_) => break,
                    Err(next) => current = next,
                }
            }
            Ok(())
        }
        fn update_confirmed_qts(
            &self,
            _key: UpdatePartitionKey,
            _qts: i64,
        ) -> Result<(), UpdatesStorageError> {
            Ok(())
        }
        fn get_confirmed_qts(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(0)
        }
        fn get_deleted_qts(&self, _key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
            Ok(0)
        }
        fn set_deleted_qts(
            &self,
            _key: UpdatePartitionKey,
            _qts: i64,
        ) -> Result<(), UpdatesStorageError> {
            Ok(())
        }
    }

    fn test_segment_store(
        pts: Arc<dyn PtsCounter>,
        seq: Arc<dyn SeqCounter>,
        account_seq: Arc<dyn AccountSeqCounter>,
        delivery_seq: Arc<dyn DeliverySeqCounter>,
        qts: Arc<dyn QtsCounter>,
    ) -> Arc<dyn CounterSegmentStore> {
        Arc::new(FollowStorageCounterSegmentStore::new(
            pts,
            seq,
            account_seq,
            delivery_seq,
            qts,
        ))
    }

    fn pts_segment_store(base: Arc<MockPtsBase>) -> Arc<dyn CounterSegmentStore> {
        let seq = Arc::new(MockSeqBase::new(0));
        let qts = Arc::new(MockQtsBase::new(0));
        test_segment_store(
            base,
            seq.clone() as Arc<dyn SeqCounter>,
            seq.clone() as Arc<dyn AccountSeqCounter>,
            seq as Arc<dyn DeliverySeqCounter>,
            qts,
        )
    }

    fn qts_segment_store(base: Arc<MockQtsBase>) -> Arc<dyn CounterSegmentStore> {
        let pts = Arc::new(MockPtsBase::new(0));
        let seq = Arc::new(MockSeqBase::new(0));
        test_segment_store(
            pts,
            seq.clone() as Arc<dyn SeqCounter>,
            seq.clone() as Arc<dyn AccountSeqCounter>,
            seq as Arc<dyn DeliverySeqCounter>,
            base,
        )
    }

    fn seq_segment_store(base: Arc<MockSeqBase>) -> Arc<dyn CounterSegmentStore> {
        let pts = Arc::new(MockPtsBase::new(0));
        let qts = Arc::new(MockQtsBase::new(0));
        test_segment_store(
            pts,
            base.clone() as Arc<dyn SeqCounter>,
            base.clone() as Arc<dyn AccountSeqCounter>,
            base as Arc<dyn DeliverySeqCounter>,
            qts,
        )
    }

    struct FailingCounterCache {
        reason: &'static str,
    }

    impl CounterCache for FailingCounterCache {
        fn incr(&self, _key: &str) -> Result<i64, UpdatesStorageError> {
            Err(UpdatesStorageError::QueryFailed(self.reason.to_string()))
        }

        fn incr_by(&self, _key: &str, _count: i64) -> Result<i64, UpdatesStorageError> {
            Err(UpdatesStorageError::QueryFailed(self.reason.to_string()))
        }

        fn get(&self, _key: &str) -> Result<Option<i64>, UpdatesStorageError> {
            Err(UpdatesStorageError::QueryFailed(self.reason.to_string()))
        }

        fn init_if_absent(&self, _key: &str, _initial: i64) -> Result<i64, UpdatesStorageError> {
            Err(UpdatesStorageError::QueryFailed(self.reason.to_string()))
        }

        fn advance_to(&self, _key: &str, _target: i64) -> Result<i64, UpdatesStorageError> {
            Err(UpdatesStorageError::QueryFailed(self.reason.to_string()))
        }
    }

    /// A cache outage and a healthy cache reserve adjacent ranges from one durable counter.
    #[test]
    fn should_keep_delivery_ranges_disjoint_when_one_cache_fails() {
        use crate::updates::backends::memory::MemorySeqCounter;

        let storage = Arc::new(MemorySeqCounter::default());
        let segments = test_segment_store(
            Arc::new(MockPtsBase::new(0)),
            storage.clone(),
            storage.clone(),
            storage.clone(),
            Arc::new(MockQtsBase::new(0)),
        );
        let fallback = CachedDeliverySeqCounter::new(
            Arc::new(FailingCounterCache {
                reason: "unavailable",
            }),
            storage.clone(),
            segments.clone(),
            "delivery",
        )
        .with_segment_size(1);
        let cached = CachedDeliverySeqCounter::new(
            Arc::new(InMemoryCounterCache::new()),
            storage.clone(),
            segments,
            "delivery",
        )
        .with_segment_size(1);
        let key = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 3,
        };

        assert_eq!(fallback.advance_delivery_seq(key, 2).unwrap(), 2);
        assert_eq!(cached.advance_delivery_seq(key, 3).unwrap(), 5);
        assert_eq!(fallback.advance_delivery_seq(key, 2).unwrap(), 7);
        assert!(storage.advance_delivery_seq(key, i64::MAX).is_err());
        assert_eq!(storage.current_delivery_seq(key).unwrap(), 7);
    }

    struct LeaseFailingSegmentStore;

    impl CounterSegmentStore for LeaseFailingSegmentStore {
        fn lease_segment(
            &self,
            _kind: CounterKind,
            _key: UpdatePartitionKey,
            _requested: i64,
        ) -> Result<CounterSegment, UpdatesStorageError> {
            Err(UpdatesStorageError::QueryFailed(
                "segment store unavailable".to_string(),
            ))
        }

        fn advance_to(
            &self,
            _kind: CounterKind,
            _key: UpdatePartitionKey,
            _target: i64,
        ) -> Result<(), UpdatesStorageError> {
            Err(UpdatesStorageError::QueryFailed(
                "segment store unavailable".to_string(),
            ))
        }

        fn current(
            &self,
            _kind: CounterKind,
            _key: UpdatePartitionKey,
        ) -> Result<i64, UpdatesStorageError> {
            Ok(0)
        }
    }

    #[test]
    fn redis_unavailable_falls_back_to_follow_storage_without_backward() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let base = Arc::new(MockPtsBase::new(100));
        let counter = CachedPtsCounter::new(
            Arc::new(FailingCounterCache {
                reason: "redis unavailable",
            }),
            base.clone(),
            pts_segment_store(base.clone()),
            "updates:counter_cache",
        )
        .with_segment_size(8);

        assert_eq!(
            counter.next_pts(partition).unwrap(),
            101,
            "fallback must allocate from durable DB watermark, not from Redis ceil"
        );
        assert_eq!(
            base.current_pts(partition).unwrap(),
            108,
            "fallback still leases a durable high watermark before returning"
        );
        assert_eq!(
            counter.advance_pts(partition, 3).unwrap(),
            111,
            "subsequent fallback count allocation must continue after the DB watermark"
        );
        assert_eq!(base.current_pts(partition).unwrap(), 116);
    }

    #[test]
    fn cached_counter_rejects_allocation_when_segment_exhausted_and_db_unavailable() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let cache = Arc::new(InMemoryCounterCache::new());
        let cache_key = build_counter_cache_key(
            "updates:counter_cache",
            partition,
            CounterKind::Pts.as_str(),
        );
        let limit_key = build_counter_limit_key(
            "updates:counter_cache",
            partition,
            CounterKind::Pts.as_str(),
        );
        cache.advance_to(&cache_key, 2).unwrap();
        cache.advance_to(&limit_key, 2).unwrap();

        let base = Arc::new(MockPtsBase::new(2));
        let counter = CachedPtsCounter::new(
            cache.clone(),
            base,
            Arc::new(LeaseFailingSegmentStore),
            "updates:counter_cache",
        )
        .with_segment_size(2);

        let error = counter
            .next_pts(partition)
            .expect_err("segment exhaustion with unavailable DB must fail closed");
        assert!(
            error.to_string().contains("segment store unavailable"),
            "unexpected error: {error}"
        );
        assert_eq!(
            cache.get(&cache_key).unwrap(),
            Some(2),
            "cache value must not advance when DB lease fails"
        );
        assert_eq!(cache.get(&limit_key).unwrap(), Some(2));
    }

    #[test]
    fn cached_pts_counter_lazy_loads_on_miss_and_writes_back_max() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let cache = Arc::new(InMemoryCounterCache::new());
        let base = Arc::new(MockPtsBase::new(41));
        let segment_store = pts_segment_store(base.clone());
        let counter =
            CachedPtsCounter::new(cache, base.clone(), segment_store, "updates:counter_cache");

        assert_eq!(counter.current_pts(partition).unwrap(), 41);
        assert_eq!(counter.next_pts(partition).unwrap(), 42);
        assert_eq!(counter.next_pts(partition).unwrap(), 43);
        assert_eq!(counter.current_pts(partition).unwrap(), 43);
        assert_eq!(base.current_pts(partition).unwrap(), 169);
        assert_eq!(base.calls(), 3);
    }

    #[test]
    fn cached_pts_counter_cache_hit_skips_base_reload() {
        let partition = UpdatePartitionKey::User {
            app_id: 1,
            user_id: 2,
        };
        let cache = Arc::new(InMemoryCounterCache::new());
        let base = Arc::new(MockPtsBase::new(7));
        let segment_store = pts_segment_store(base.clone());
        let counter =
            CachedPtsCounter::new(cache, base.clone(), segment_store, "updates:counter_cache");

        assert_eq!(counter.next_pts(partition).unwrap(), 8);
        assert_eq!(counter.next_pts(partition).unwrap(), 9);
        assert_eq!(counter.current_pts(partition).unwrap(), 9);
        assert_eq!(base.current_pts(partition).unwrap(), 135);
        assert_eq!(base.calls(), 3);
    }

    #[test]
    fn cached_pts_counter_advance_count_uses_single_segment_allocation() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let cache = Arc::new(InMemoryCounterCache::new());
        let base = Arc::new(MockPtsBase::new(10));
        let segment_store = pts_segment_store(base.clone());
        let counter =
            CachedPtsCounter::new(cache, base.clone(), segment_store, "updates:counter_cache");

        assert_eq!(counter.advance_pts(partition, 5).unwrap(), 15);
        assert_eq!(counter.current_pts(partition).unwrap(), 15);
        assert_eq!(base.current_pts(partition).unwrap(), 138);
        assert_eq!(
            base.calls(),
            3,
            "cached count allocation should load the base watermark once and must not fall back to next_pts loop"
        );
    }

    #[test]
    fn counter_recovers_from_watermark_never_backward() {
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        let base = Arc::new(MockPtsBase::new(10));
        let first_counter = CachedPtsCounter::new(
            Arc::new(InMemoryCounterCache::new()),
            base.clone(),
            pts_segment_store(base.clone()),
            "updates:counter_cache",
        )
        .with_segment_size(10);

        assert_eq!(first_counter.next_pts(partition).unwrap(), 11);
        assert_eq!(first_counter.next_pts(partition).unwrap(), 12);
        assert_eq!(
            base.current_pts(partition).unwrap(),
            20,
            "DB watermark is persisted to the segment end before cache allocation"
        );

        let recovered_counter = CachedPtsCounter::new(
            Arc::new(InMemoryCounterCache::new()),
            base.clone(),
            pts_segment_store(base.clone()),
            "updates:counter_cache",
        )
        .with_segment_size(10);

        assert_eq!(
            recovered_counter.next_pts(partition).unwrap(),
            21,
            "cache loss must continue after the durable watermark and must not reuse 13..20"
        );
        assert_eq!(base.current_pts(partition).unwrap(), 30);
    }

    #[test]
    fn pts_after_cache_crash_does_not_reuse_allocated_values() {
        let partition = UpdatePartitionKey::Channel {
            app_id: 9,
            channel_id: 777,
        };
        let base = Arc::new(MockPtsBase::new(0));
        let first_counter = CachedPtsCounter::new(
            Arc::new(InMemoryCounterCache::new()),
            base.clone(),
            pts_segment_store(base.clone()),
            "updates:counter_cache",
        )
        .with_segment_size(4);

        assert_eq!(first_counter.advance_pts(partition, 3).unwrap(), 3);
        assert_eq!(base.current_pts(partition).unwrap(), 4);

        let recovered_counter = CachedPtsCounter::new(
            Arc::new(InMemoryCounterCache::new()),
            base.clone(),
            pts_segment_store(base.clone()),
            "updates:counter_cache",
        )
        .with_segment_size(4);

        assert_eq!(recovered_counter.advance_pts(partition, 2).unwrap(), 6);
        assert_eq!(
            base.current_pts(partition).unwrap(),
            8,
            "recovery leases the next segment from durable watermark 4, so 4 is skipped and never reused"
        );
    }

    #[test]
    fn cached_counter_renews_segment_when_exhausted() {
        let partition = UpdatePartitionKey::Device {
            app_id: 9,
            user_id: 42,
            device_id: 7,
        };
        let base = Arc::new(MockQtsBase::new(0));
        let counter = CachedQtsCounter::new(
            Arc::new(InMemoryCounterCache::new()),
            base.clone(),
            qts_segment_store(base.clone()),
            "updates:counter_cache",
        )
        .with_segment_size(2);

        assert_eq!(counter.next_qts(partition).unwrap(), 1);
        assert_eq!(counter.next_qts(partition).unwrap(), 2);
        assert_eq!(base.current_qts(partition).unwrap(), 2);
        assert_eq!(counter.next_qts(partition).unwrap(), 3);
        assert_eq!(base.current_qts(partition).unwrap(), 4);
    }

    #[test]
    fn cached_seq_counter_lazy_loads_and_updates_max_writer() {
        let partition = UpdatePartitionKey::User {
            app_id: 3,
            user_id: 99,
        };
        let cache = Arc::new(InMemoryCounterCache::new());
        let base = Arc::new(MockSeqBase::new(100));
        let segment_store = seq_segment_store(base.clone());
        let counter =
            CachedSeqCounter::new(cache, base.clone(), segment_store, "updates:counter_cache");

        assert_eq!(counter.current_seq(partition).unwrap(), 100);
        assert_eq!(counter.next_seq(partition).unwrap(), 101);
        assert_eq!(counter.current_seq(partition).unwrap(), 101);
        assert_eq!(base.current_seq(partition).unwrap(), 228);
        assert_eq!(base.calls(), 3);
    }

    #[test]
    fn cached_qts_counter_lazy_loads_and_updates_max_writer() {
        let partition = UpdatePartitionKey::Channel {
            app_id: 8,
            channel_id: 77,
        };
        let cache = Arc::new(InMemoryCounterCache::new());
        let base = Arc::new(MockQtsBase::new(12));
        let segment_store = qts_segment_store(base.clone());
        let counter =
            CachedQtsCounter::new(cache, base.clone(), segment_store, "updates:counter_cache");

        assert_eq!(counter.next_qts(partition).unwrap(), 13);
        assert_eq!(counter.current_qts(partition).unwrap(), 13);
        assert_eq!(base.current_qts(partition).unwrap(), 140);
        assert_eq!(base.calls(), 3);
    }

    #[test]
    fn in_memory_cache_init_if_absent_never_overwrites_existing_value() {
        let cache = InMemoryCounterCache::new();
        let key = "updates:counter_cache:u:9:42:pts";
        assert_eq!(cache.init_if_absent(key, 10).unwrap(), 10);
        assert_eq!(cache.incr(key).unwrap(), 11);
        assert_eq!(cache.init_if_absent(key, 5).unwrap(), 11);
        assert_eq!(cache.get(key).unwrap(), Some(11));
    }

    #[cfg(feature = "redis-cache")]
    #[test]
    fn redis_counter_cache_prefix_key_format() {
        let client = RedisStateClient::open("redis://127.0.0.1/")
            .expect("redis client url parse should pass");
        let cache = RedisCounterCache::with_client(client, "updates:counter_cache");
        assert_eq!(
            cache.prefixed_key("u:9:42:pts"),
            "updates:counter_cache:u:9:42:pts"
        );
    }

    #[cfg(feature = "redis-cache")]
    #[test]
    fn redis_counter_cache_rejects_invalid_url() {
        let result = RedisCounterCache::new("://bad-url", "updates:counter_cache");
        assert!(result.is_err());
    }
}
