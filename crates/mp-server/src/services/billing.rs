use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::{fs, io};

use chrono::{Datelike, Utc};
use dashmap::DashMap;
use serde::{Deserialize, Serialize};

use crate::services::billing_checker::{BillingChecker, BillingResult, QuotaError, QuotaErrorCode};

/// 订阅层级（Free / Pro / Enterprise），每个层级映射到预设的配额配置。
/// 也可选择 `Custom`，表示管理员手动设定的自定义配额。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum BillingTier {
    /// 免费版：有限的消息速率、上传带宽和超级群总数
    #[default]
    Free,
    /// 专业版：更高的配额上限，解锁部分高级功能
    Pro,
    /// 企业版：不设限额（0=无限）
    Enterprise,
    /// 自定义：管理员手动配置的配额，不对应任何预设层级
    Custom,
}

impl BillingTier {
    /// 返回该层级对应的预设 `BillingQuotaConfig`。
    /// `Custom` 层级返回与 `Free` 相同的默认值（应被覆盖）。
    pub fn default_quota(self) -> BillingQuotaConfig {
        match self {
            BillingTier::Free => BillingQuotaConfig {
                message_per_minute: 30,
                upload_bytes_per_day: 50 * 1024 * 1024, // 50 MB
                supergroup_total: 5,
                disabled_features: {
                    let mut s = HashSet::new();
                    s.insert("messages.schedule".to_string());
                    s.insert("channels.analytics".to_string());
                    s
                },
            },
            BillingTier::Pro => BillingQuotaConfig {
                message_per_minute: 300,
                upload_bytes_per_day: 2 * 1024 * 1024 * 1024, // 2 GB
                supergroup_total: 50,
                disabled_features: HashSet::new(),
            },
            BillingTier::Enterprise => BillingQuotaConfig {
                message_per_minute: 0, // 0 = 无限
                upload_bytes_per_day: 0,
                supergroup_total: 0,
                disabled_features: HashSet::new(),
            },
            BillingTier::Custom => BillingQuotaConfig::default(),
        }
    }

    /// 从字符串解析层级名称
    pub fn from_str_name(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "free" => Some(Self::Free),
            "pro" => Some(Self::Pro),
            "enterprise" => Some(Self::Enterprise),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    /// 返回层级名称
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Free => "free",
            Self::Pro => "pro",
            Self::Enterprise => "enterprise",
            Self::Custom => "custom",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BillingQuotaConfig {
    pub message_per_minute: u64,
    pub upload_bytes_per_day: u64,
    pub supergroup_total: u64,
    pub disabled_features: HashSet<String>,
}

#[derive(Debug, Clone, Default)]
pub struct BillingUsageSnapshot {
    pub message_window_start: i64,
    pub message_count: u64,
    pub upload_day_key: i32,
    pub upload_bytes: u64,
    pub supergroup_count: u64,
}

/// 用量历史条目（单个窗口的消息计数快照）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageHistoryEntry {
    pub window_start: i64,
    pub message_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedBillingQuotaEntry {
    app_id: i64,
    message_per_minute: u64,
    upload_bytes_per_day: u64,
    supergroup_total: u64,
    disabled_features: Vec<String>,
}

impl PersistedBillingQuotaEntry {
    fn from_quota(app_id: i64, quota: BillingQuotaConfig) -> Self {
        let mut disabled_features = quota.disabled_features.into_iter().collect::<Vec<_>>();
        disabled_features.sort();
        Self {
            app_id,
            message_per_minute: quota.message_per_minute,
            upload_bytes_per_day: quota.upload_bytes_per_day,
            supergroup_total: quota.supergroup_total,
            disabled_features,
        }
    }

    fn into_quota(self) -> BillingQuotaConfig {
        BillingQuotaConfig {
            message_per_minute: self.message_per_minute,
            upload_bytes_per_day: self.upload_bytes_per_day,
            supergroup_total: self.supergroup_total,
            disabled_features: self.disabled_features.into_iter().collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedBillingQuotaStore {
    version: u32,
    quotas: Vec<PersistedBillingQuotaEntry>,
}

const BILLING_QUOTA_STORE_VERSION: u32 = 1;

/// Webhook 事件重放保护：允许的最大时间偏移（秒）
const WEBHOOK_TIMESTAMP_TOLERANCE_SECS: i64 = 300; // 5 分钟

#[derive(Debug, Default)]
pub struct BillingService {
    quotas: DashMap<i64, BillingQuotaConfig>,
    tiers: DashMap<i64, BillingTier>,
    usage: DashMap<i64, BillingUsageSnapshot>,
    default_quota: BillingQuotaConfig,
    persist_path: Option<PathBuf>,
    persist_lock: Mutex<()>,
    /// 已处理的 webhook event_id → 处理时的 UNIX 时间戳（用于幂等去重）
    processed_events: DashMap<String, i64>,
    #[cfg(feature = "diesel-backend")]
    sql_store: Mutex<Option<SqlBillingQuotaStore>>,
}

impl BillingService {
    pub fn new(default_quota: BillingQuotaConfig) -> Self {
        Self::new_with_persistence(default_quota, None)
    }

    pub fn new_with_persistence(
        default_quota: BillingQuotaConfig,
        persist_path: Option<PathBuf>,
    ) -> Self {
        let service = Self {
            quotas: DashMap::new(),
            tiers: DashMap::new(),
            usage: DashMap::new(),
            default_quota,
            persist_path,
            persist_lock: Mutex::new(()),
            processed_events: DashMap::new(),
            #[cfg(feature = "diesel-backend")]
            sql_store: Mutex::new(None),
        };
        service.load_persisted_quotas();
        service
    }

    pub fn from_env_defaults() -> Self {
        let message_per_minute = std::env::var("BILLING_DEFAULT_MESSAGE_PER_MINUTE")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let upload_bytes_per_day = std::env::var("BILLING_DEFAULT_UPLOAD_BYTES_PER_DAY")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let supergroup_total = std::env::var("BILLING_DEFAULT_SUPERGROUP_TOTAL")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let persist_path = std::env::var("BILLING_QUOTA_PERSIST_PATH")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        Self::new_with_persistence(
            BillingQuotaConfig {
                message_per_minute,
                upload_bytes_per_day,
                supergroup_total,
                disabled_features: HashSet::new(),
            },
            persist_path,
        )
    }

    pub fn set_quota(&self, app_id: i64, quota: BillingQuotaConfig) {
        if app_id > 0 {
            self.quotas.insert(app_id, quota.clone());
            if let Err(err) = self.persist_quota_to_sql(app_id, &quota) {
                log::warn!(
                    "persist billing quota to sql failed after set_quota: app_id={}, error={}",
                    app_id,
                    err
                );
            }
            if let Err(err) = self.persist_quotas() {
                log::warn!(
                    "persist billing quota failed after set_quota: app_id={}, error={}",
                    app_id,
                    err
                );
            }
        }
    }

    pub fn quota_of(&self, app_id: i64) -> BillingQuotaConfig {
        self.quotas
            .get(&app_id)
            .map(|v| v.clone())
            .unwrap_or_else(|| self.default_quota.clone())
    }

    pub fn usage_of(&self, app_id: i64) -> BillingUsageSnapshot {
        self.usage
            .get(&app_id)
            .map(|v| v.clone())
            .unwrap_or_default()
    }

    /// 为指定 app 设置订阅层级，同时自动应用该层级的预设配额。
    /// 如果 `tier` 为 `Custom`，则仅更新 tier 标记，不覆盖现有自定义配额。
    pub fn set_tier(&self, app_id: i64, tier: BillingTier) {
        if app_id <= 0 {
            return;
        }
        self.tiers.insert(app_id, tier);
        if tier != BillingTier::Custom {
            self.set_quota(app_id, tier.default_quota());
        }
        log::info!(
            "billing tier updated: app_id={}, tier={}",
            app_id,
            tier.as_str()
        );
    }

    /// 查询指定 app 的当前订阅层级。
    /// 如果未显式设置过 tier，返回 `Free`。
    pub fn tier_of(&self, app_id: i64) -> BillingTier {
        self.tiers
            .get(&app_id)
            .map(|v| *v)
            .unwrap_or(BillingTier::Free)
    }

    /// 列出所有已设置 tier 的 app 条目
    pub fn list_tier_entries(&self) -> Vec<(i64, BillingTier)> {
        self.tiers
            .iter()
            .map(|entry| (*entry.key(), *entry.value()))
            .collect()
    }

    pub fn list_quota_entries(&self) -> Vec<(i64, BillingQuotaConfig)> {
        self.quotas
            .iter()
            .map(|entry| (*entry.key(), entry.value().clone()))
            .collect()
    }

    pub fn default_quota(&self) -> BillingQuotaConfig {
        self.default_quota.clone()
    }

    // ── Webhook 幂等/反重放 ──────────────────────────────────────────

    /// 检查 `event_id` 是否已经处理过（幂等检查）。
    pub fn is_duplicate_event(&self, event_id: &str) -> bool {
        self.processed_events.contains_key(event_id)
    }

    /// 将 `event_id` 标记为已处理。
    pub fn record_event(&self, event_id: String) {
        let now = Utc::now().timestamp();
        self.processed_events.insert(event_id, now);
    }

    /// 清理超出保留窗口的已处理事件记录。
    /// 默认保留 2 × tolerance (10 分钟) 内的记录。
    pub fn purge_stale_events(&self) {
        let cutoff = Utc::now().timestamp() - WEBHOOK_TIMESTAMP_TOLERANCE_SECS * 2;
        self.processed_events.retain(|_, ts| *ts > cutoff);
    }

    /// 验证 webhook 时间戳是否在允许窗口内（±5 分钟）。
    /// 返回 `true` 表示时间戳合法。
    pub fn is_timestamp_valid(timestamp: i64) -> bool {
        let now = Utc::now().timestamp();
        let drift = (now - timestamp).abs();
        drift <= WEBHOOK_TIMESTAMP_TOLERANCE_SECS
    }

    #[cfg(feature = "diesel-backend")]
    /// Uses SQL quota persistence when the standalone or existing platform table permits it.
    pub fn set_sql_pool(&self, pool: crate::db::DbPool) -> Result<(), String> {
        let store = SqlBillingQuotaStore::new(pool);
        if !store.ensure_schema()? {
            *self
                .sql_store
                .lock()
                .map_err(|err| format!("billing sql store lock poisoned: {err}"))? = None;
            tracing::debug!("legacy billing quota table absent from migrated IM database");
            return Ok(());
        }
        let rows = store.load_quotas()?;
        for (app_id, quota) in rows {
            self.quotas.insert(app_id, quota);
        }
        let mut guard = self
            .sql_store
            .lock()
            .map_err(|err| format!("billing sql store lock poisoned: {err}"))?;
        *guard = Some(store);
        Ok(())
    }

    #[cfg(not(feature = "diesel-backend"))]
    pub fn set_sql_pool(&self, _pool: ()) -> Result<(), String> {
        Err("billing sql persistence requires sql backend feature".to_string())
    }

    fn load_persisted_quotas(&self) {
        let Some(path) = &self.persist_path else {
            return;
        };
        if !path.exists() {
            return;
        }
        let _guard = match self.persist_lock.lock() {
            Ok(guard) => guard,
            Err(err) => {
                log::warn!("load persisted billing quotas lock poisoned: {}", err);
                return;
            }
        };
        let raw = match fs::read(path) {
            Ok(v) => v,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return,
            Err(err) => {
                log::warn!(
                    "read persisted billing quotas failed: path={}, error={}",
                    path.display(),
                    err
                );
                return;
            }
        };
        let store: PersistedBillingQuotaStore = match serde_json::from_slice(&raw) {
            Ok(v) => v,
            Err(err) => {
                log::warn!(
                    "parse persisted billing quotas failed: path={}, error={}",
                    path.display(),
                    err
                );
                self.quarantine_corrupt_file(path);
                return;
            }
        };
        if store.version != BILLING_QUOTA_STORE_VERSION {
            log::warn!(
                "unsupported billing quota store version: path={}, version={}, expected={}",
                path.display(),
                store.version,
                BILLING_QUOTA_STORE_VERSION
            );
            self.quarantine_corrupt_file(path);
            return;
        }
        for entry in store.quotas {
            if entry.app_id > 0 {
                self.quotas.insert(entry.app_id, entry.into_quota());
            }
        }
    }

    fn quarantine_corrupt_file(&self, path: &Path) {
        let backup_path = Self::corrupt_backup_path(path);
        if backup_path.exists() {
            let _ = fs::remove_file(&backup_path);
        }
        if let Err(err) = fs::rename(path, &backup_path) {
            log::warn!(
                "quarantine billing quota file failed: source={}, target={}, error={}",
                path.display(),
                backup_path.display(),
                err
            );
            if let Ok(content) = fs::read(path) {
                if let Err(copy_err) = fs::write(&backup_path, content) {
                    log::warn!(
                        "backup corrupted billing quota file failed: target={}, error={}",
                        backup_path.display(),
                        copy_err
                    );
                }
            }
        }
    }

    fn atomic_tmp_path(path: &Path) -> PathBuf {
        PathBuf::from(format!("{}.tmp", path.display()))
    }

    fn corrupt_backup_path(path: &Path) -> PathBuf {
        PathBuf::from(format!("{}.corrupt", path.display()))
    }

    fn persist_quotas(&self) -> Result<(), String> {
        let Some(path) = &self.persist_path else {
            return Ok(());
        };
        let _guard = self
            .persist_lock
            .lock()
            .map_err(|err| format!("lock poisoned: {err}"))?;
        let mut rows = self
            .list_quota_entries()
            .into_iter()
            .map(|(app_id, quota)| PersistedBillingQuotaEntry::from_quota(app_id, quota))
            .collect::<Vec<_>>();
        rows.sort_by_key(|row| row.app_id);
        let payload = PersistedBillingQuotaStore {
            version: BILLING_QUOTA_STORE_VERSION,
            quotas: rows,
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| {
                format!(
                    "create billing persist parent failed {}: {err}",
                    parent.display()
                )
            })?;
        }
        let json = serde_json::to_vec_pretty(&payload)
            .map_err(|err| format!("serialize billing quotas failed: {err}"))?;
        let tmp_path = Self::atomic_tmp_path(path);
        fs::write(&tmp_path, json).map_err(|err| {
            format!(
                "write billing quota tmp file failed {}: {err}",
                tmp_path.display()
            )
        })?;
        if let Err(err) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!(
                "rename billing quota tmp file failed {} -> {}: {err}",
                tmp_path.display(),
                path.display()
            ));
        }
        Ok(())
    }

    #[cfg(feature = "diesel-backend")]
    fn persist_quota_to_sql(&self, app_id: i64, quota: &BillingQuotaConfig) -> Result<(), String> {
        let store = {
            let guard = self
                .sql_store
                .lock()
                .map_err(|err| format!("billing sql store lock poisoned: {err}"))?;
            guard.clone()
        };
        let Some(store) = store else {
            return Ok(());
        };
        store.upsert_quota(app_id, quota)
    }

    #[cfg(not(feature = "diesel-backend"))]
    fn persist_quota_to_sql(
        &self,
        _app_id: i64,
        _quota: &BillingQuotaConfig,
    ) -> Result<(), String> {
        Ok(())
    }

    fn current_day_key() -> i32 {
        let now = Utc::now().date_naive();
        now.year() * 10_000 + i32::from(now.month() as u16) * 100 + i32::from(now.day() as u16)
    }

    fn check_feature_internal(&self, app_id: i64, feature: &str) -> BillingResult<()> {
        if app_id <= 0 {
            return Ok(());
        }
        let quota = self.quota_of(app_id);
        if quota.disabled_features.contains(feature) {
            return Err(QuotaError::new(
                QuotaErrorCode::FeatureNotAvailable,
                format!("feature disabled: {feature}"),
            )
            .with_scope(app_id.to_string())
            .with_resource(feature.to_string()));
        }
        Ok(())
    }

    fn check_message_quota_internal(&self, app_id: i64) -> BillingResult<()> {
        if app_id <= 0 {
            return Ok(());
        }
        let quota = self.quota_of(app_id);
        if quota.message_per_minute == 0 {
            return Ok(());
        }
        let now = Utc::now().timestamp();
        let mut usage = self.usage.entry(app_id).or_default();
        let window_start = now - (now % 60);
        if usage.message_window_start != window_start {
            usage.message_window_start = window_start;
            usage.message_count = 0;
        }
        if usage.message_count >= quota.message_per_minute {
            let retry_after = (window_start + 60 - now).max(1) as u64;
            return Err(
                QuotaError::new(QuotaErrorCode::QuotaExceeded, "message quota exceeded")
                    .with_scope(app_id.to_string())
                    .with_resource("message")
                    .with_retry_after(retry_after),
            );
        }
        usage.message_count = usage.message_count.saturating_add(1);
        Ok(())
    }

    fn check_upload_quota_internal(&self, app_id: i64, file_size: u64) -> BillingResult<()> {
        if app_id <= 0 {
            return Ok(());
        }
        let quota = self.quota_of(app_id);
        if quota.upload_bytes_per_day == 0 {
            return Ok(());
        }
        let day_key = Self::current_day_key();
        let mut usage = self.usage.entry(app_id).or_default();
        if usage.upload_day_key != day_key {
            usage.upload_day_key = day_key;
            usage.upload_bytes = 0;
        }
        let next = usage.upload_bytes.saturating_add(file_size);
        if next > quota.upload_bytes_per_day {
            return Err(
                QuotaError::new(QuotaErrorCode::QuotaExceeded, "upload quota exceeded")
                    .with_scope(app_id.to_string())
                    .with_resource("file_upload"),
            );
        }
        usage.upload_bytes = next;
        Ok(())
    }

    fn check_supergroup_quota_internal(&self, app_id: i64) -> BillingResult<()> {
        if app_id <= 0 {
            return Ok(());
        }
        let quota = self.quota_of(app_id);
        if quota.supergroup_total == 0 {
            return Ok(());
        }
        let mut usage = self.usage.entry(app_id).or_default();
        if usage.supergroup_count >= quota.supergroup_total {
            return Err(QuotaError::new(
                QuotaErrorCode::QuotaExceeded,
                "supergroup quota exceeded",
            )
            .with_scope(app_id.to_string())
            .with_resource("supergroup"));
        }
        usage.supergroup_count = usage.supergroup_count.saturating_add(1);
        Ok(())
    }

    // ── 用量自动递增（由写入路径调用） ──────────────────────────────

    /// 递增消息用量计数（不做配额检查）。
    /// 由 PTS 写入路径调用，实现消息计数自动递增。
    pub fn increment_message_count(&self, app_id: i64) {
        if app_id <= 0 {
            return;
        }
        let now = chrono::Utc::now().timestamp();
        let mut usage = self.usage.entry(app_id).or_default();
        let window_start = now - (now % 60);
        if usage.message_window_start != window_start {
            // 记录历史：将过期窗口的计数保存到历史记录
            if usage.message_count > 0 {
                self.record_usage_history_entry(
                    app_id,
                    usage.message_window_start,
                    usage.message_count,
                );
            }
            usage.message_window_start = window_start;
            usage.message_count = 0;
        }
        usage.message_count = usage.message_count.saturating_add(1);
    }

    /// 递增上传用量（按字节数）。
    pub fn increment_upload_bytes(&self, app_id: i64, bytes: u64) {
        if app_id <= 0 || bytes == 0 {
            return;
        }
        let day_key = Self::current_day_key();
        let mut usage = self.usage.entry(app_id).or_default();
        if usage.upload_day_key != day_key {
            usage.upload_day_key = day_key;
            usage.upload_bytes = 0;
        }
        usage.upload_bytes = usage.upload_bytes.saturating_add(bytes);
    }

    // ── 用量历史记录 ─────────────────────────────────────────────

    fn record_usage_history_entry(&self, app_id: i64, window_start: i64, message_count: u64) {
        let history = self.usage_history();
        history.entry(app_id).or_default().push(UsageHistoryEntry {
            window_start,
            message_count,
        });
    }

    /// 获取用量历史（最近 N 个窗口条目）
    pub fn get_usage_history(&self, app_id: i64, limit: usize) -> Vec<UsageHistoryEntry> {
        let history = self.usage_history();
        match history.get(&app_id) {
            Some(entries) => {
                let entries = entries.value();
                let start = entries.len().saturating_sub(limit);
                entries[start..].to_vec()
            }
            None => Vec::new(),
        }
    }

    fn usage_history(&self) -> &DashMap<i64, Vec<UsageHistoryEntry>> {
        static HISTORY: OnceLock<DashMap<i64, Vec<UsageHistoryEntry>>> = OnceLock::new();
        HISTORY.get_or_init(DashMap::new)
    }

    // ── 订阅宽限期 ──────────────────────────────────────────────

    /// 设置订阅取消后的宽限期（7天），期间保留原有配额。
    pub fn set_grace_period(&self, app_id: i64, grace_until: i64) {
        if app_id <= 0 {
            return;
        }
        let grace_periods = self.grace_periods();
        grace_periods.insert(app_id, grace_until);
        log::info!(
            "billing grace period set: app_id={}, grace_until={}",
            app_id,
            grace_until,
        );
    }

    /// 检查宽限期是否已过期，若已过期则执行实际降级。
    pub fn check_and_apply_grace_expiry(&self, app_id: i64) {
        let grace_periods = self.grace_periods();
        if let Some(entry) = grace_periods.get(&app_id) {
            let now = chrono::Utc::now().timestamp();
            if now >= *entry {
                drop(entry);
                grace_periods.remove(&app_id);
                self.set_tier(app_id, BillingTier::Free);
                log::info!(
                    "billing grace period expired: app_id={}, downgraded to Free",
                    app_id,
                );
            }
        }
    }

    /// 查询宽限期截止时间（None = 无宽限期）
    pub fn grace_period_until(&self, app_id: i64) -> Option<i64> {
        self.grace_periods().get(&app_id).map(|v| *v)
    }

    fn grace_periods(&self) -> &DashMap<i64, i64> {
        static GRACE: OnceLock<DashMap<i64, i64>> = OnceLock::new();
        GRACE.get_or_init(DashMap::new)
    }
}

#[cfg(feature = "diesel-backend")]
#[derive(Clone, Debug)]
struct SqlBillingQuotaStore {
    pool: crate::db::DbPool,
}

#[cfg(feature = "diesel-backend")]
impl SqlBillingQuotaStore {
    fn new(pool: crate::db::DbPool) -> Self {
        Self { pool }
    }

    /// Validates an existing platform quota table or installs the legacy standalone schema.
    fn ensure_schema(&self) -> Result<bool, String> {
        use diesel::{sql_types::Bool, RunQueryDsl};

        #[derive(diesel::QueryableByName)]
        struct QuotasPresent {
            #[diesel(sql_type = Bool)]
            present: bool,
        }
        let mut conn = self
            .pool
            .get()
            .map_err(|err| format!("get billing sql connection failed: {err}"))?;
        if crate::db::im_schema_installed(&mut conn)
            .map_err(|err| format!("check IM schema: {err}"))?
        {
            return diesel::sql_query(
                "SELECT pg_catalog.to_regclass('public.billing_quotas') IS NOT NULL AS present",
            )
            .get_result::<QuotasPresent>(&mut conn)
            .map(|row| row.present)
            .map_err(|err| format!("check legacy billing_quotas table: {err}"));
        }
        diesel::sql_query(Self::create_table_sql())
            .execute(&mut conn)
            .map_err(|err| format!("create billing_quotas table failed: {err}"))?;
        Ok(true)
    }

    fn load_quotas(&self) -> Result<Vec<(i64, BillingQuotaConfig)>, String> {
        use diesel::RunQueryDsl;
        let mut conn = self
            .pool
            .get()
            .map_err(|err| format!("get billing sql connection failed: {err}"))?;
        let rows = diesel::sql_query(Self::select_all_sql())
            .load::<BillingQuotaRow>(&mut conn)
            .map_err(|err| format!("load billing quotas from sql failed: {err}"))?;
        let mut result = Vec::with_capacity(rows.len());
        for row in rows {
            if row.app_id <= 0 {
                continue;
            }
            result.push((row.app_id, row.into_quota()));
        }
        Ok(result)
    }

    fn upsert_quota(&self, app_id: i64, quota: &BillingQuotaConfig) -> Result<(), String> {
        use diesel::sql_types::{BigInt, Text};
        use diesel::RunQueryDsl;
        let mut conn = self
            .pool
            .get()
            .map_err(|err| format!("get billing sql connection failed: {err}"))?;
        let payload = Self::serialize_disabled_features(&quota.disabled_features)?;
        let message_per_minute = i64::try_from(quota.message_per_minute)
            .map_err(|_| "message_per_minute exceeds BIGINT range".to_string())?;
        let upload_bytes_per_day = i64::try_from(quota.upload_bytes_per_day)
            .map_err(|_| "upload_bytes_per_day exceeds BIGINT range".to_string())?;
        let supergroup_total = i64::try_from(quota.supergroup_total)
            .map_err(|_| "supergroup_total exceeds BIGINT range".to_string())?;
        let query = diesel::sql_query(Self::upsert_sql())
            .bind::<BigInt, _>(app_id)
            .bind::<BigInt, _>(message_per_minute)
            .bind::<BigInt, _>(upload_bytes_per_day)
            .bind::<BigInt, _>(supergroup_total)
            .bind::<Text, _>(payload);
        query
            .execute(&mut conn)
            .map_err(|err| format!("upsert billing quota to sql failed: {err}"))?;
        Ok(())
    }

    fn serialize_disabled_features(features: &HashSet<String>) -> Result<String, String> {
        let mut values = features.iter().cloned().collect::<Vec<_>>();
        values.sort();
        serde_json::to_string(&values)
            .map_err(|err| format!("serialize disabled_features failed: {err}"))
    }

    fn parse_disabled_features(raw: &str) -> HashSet<String> {
        match serde_json::from_str::<Vec<String>>(raw) {
            Ok(values) => values.into_iter().collect(),
            Err(_) => raw
                .split(',')
                .map(|item| item.trim().to_string())
                .filter(|item| !item.is_empty())
                .collect(),
        }
    }

    #[cfg(feature = "diesel-backend")]
    fn create_table_sql() -> &'static str {
        "CREATE TABLE IF NOT EXISTS public.billing_quotas (\
            app_id BIGINT PRIMARY KEY,\
            message_per_minute BIGINT NOT NULL DEFAULT 0,\
            upload_bytes_per_day BIGINT NOT NULL DEFAULT 0,\
            supergroup_total BIGINT NOT NULL DEFAULT 0,\
            disabled_features TEXT NOT NULL DEFAULT '[]',\
            updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()\
        )"
    }

    #[cfg(feature = "diesel-backend")]
    fn upsert_sql() -> &'static str {
        "INSERT INTO public.billing_quotas (app_id, message_per_minute, upload_bytes_per_day, supergroup_total, disabled_features, updated_at) \
         VALUES ($1, $2, $3, $4, $5, NOW()) \
         ON CONFLICT (app_id) DO UPDATE SET \
             message_per_minute = EXCLUDED.message_per_minute,\
             upload_bytes_per_day = EXCLUDED.upload_bytes_per_day,\
             supergroup_total = EXCLUDED.supergroup_total,\
             disabled_features = EXCLUDED.disabled_features,\
             updated_at = NOW()"
    }

    fn select_all_sql() -> &'static str {
        "SELECT app_id, message_per_minute, upload_bytes_per_day, supergroup_total, disabled_features FROM public.billing_quotas"
    }
}

#[cfg(feature = "diesel-backend")]
#[derive(diesel::deserialize::QueryableByName)]
struct BillingQuotaRow {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    app_id: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    message_per_minute: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    upload_bytes_per_day: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    supergroup_total: i64,
    #[diesel(sql_type = diesel::sql_types::Text)]
    disabled_features: String,
}

#[cfg(feature = "diesel-backend")]
impl BillingQuotaRow {
    fn into_quota(self) -> BillingQuotaConfig {
        BillingQuotaConfig {
            message_per_minute: u64::try_from(self.message_per_minute).unwrap_or(0),
            upload_bytes_per_day: u64::try_from(self.upload_bytes_per_day).unwrap_or(0),
            supergroup_total: u64::try_from(self.supergroup_total).unwrap_or(0),
            disabled_features: SqlBillingQuotaStore::parse_disabled_features(
                self.disabled_features.as_str(),
            ),
        }
    }
}

static GLOBAL_BILLING_SERVICE: OnceLock<Arc<BillingService>> = OnceLock::new();

pub fn global_billing_service() -> Arc<BillingService> {
    GLOBAL_BILLING_SERVICE
        .get_or_init(|| Arc::new(BillingService::from_env_defaults()))
        .clone()
}

#[cfg(feature = "diesel-backend")]
pub fn configure_global_billing_sql_pool(pool: crate::db::DbPool) -> Result<(), String> {
    global_billing_service().set_sql_pool(pool)
}

#[derive(Debug, Clone)]
pub struct InMemoryBillingChecker {
    service: Arc<BillingService>,
}

impl InMemoryBillingChecker {
    pub fn new(service: Arc<BillingService>) -> Self {
        Self { service }
    }
}

#[async_trait::async_trait]
impl BillingChecker for InMemoryBillingChecker {
    async fn check_message_quota(&self, app_id: i64) -> BillingResult<()> {
        self.service.check_message_quota_internal(app_id)
    }

    async fn check_upload_quota(&self, app_id: i64, file_size: u64) -> BillingResult<()> {
        self.service.check_upload_quota_internal(app_id, file_size)
    }

    async fn check_supergroup_quota(&self, app_id: i64) -> BillingResult<()> {
        self.service.check_supergroup_quota_internal(app_id)
    }

    async fn check_feature(&self, app_id: i64, feature: &str) -> BillingResult<()> {
        self.service.check_feature_internal(app_id, feature)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{BillingQuotaConfig, BillingService, BillingTier, InMemoryBillingChecker};
    use crate::services::billing_checker::BillingChecker;

    #[tokio::test]
    async fn message_quota_blocks_after_limit() {
        let service = BillingService::new(BillingQuotaConfig {
            message_per_minute: 1,
            ..Default::default()
        });
        let checker = InMemoryBillingChecker::new(std::sync::Arc::new(service));
        checker
            .check_message_quota(1001)
            .await
            .expect("first message should pass");
        let err = checker
            .check_message_quota(1001)
            .await
            .expect_err("second message should be rejected");
        assert_eq!(
            err.resource.as_deref(),
            Some("message"),
            "resource should mark message quota"
        );
    }

    #[test]
    fn quota_persistence_roundtrip_loads_from_file() {
        let tempdir = tempfile::tempdir().expect("create tempdir should succeed");
        let quota_file = tempdir.path().join("billing").join("quotas.json");
        let service = BillingService::new_with_persistence(
            BillingQuotaConfig::default(),
            Some(quota_file.clone()),
        );
        let mut disabled_features = HashSet::new();
        disabled_features.insert("messages.editMessage".to_string());
        service.set_quota(
            2001,
            BillingQuotaConfig {
                message_per_minute: 10,
                upload_bytes_per_day: 1024,
                supergroup_total: 3,
                disabled_features,
            },
        );
        assert!(quota_file.exists(), "quota file should be persisted");

        let restored = BillingService::new_with_persistence(
            BillingQuotaConfig::default(),
            Some(quota_file.clone()),
        );
        let quota = restored.quota_of(2001);
        assert_eq!(quota.message_per_minute, 10);
        assert_eq!(quota.upload_bytes_per_day, 1024);
        assert_eq!(quota.supergroup_total, 3);
        assert!(
            quota.disabled_features.contains("messages.editMessage"),
            "disabled feature should survive persistence"
        );
        let tmp_file = std::path::PathBuf::from(format!("{}.tmp", quota_file.display()));
        assert!(
            !tmp_file.exists(),
            "tmp file should not remain after atomic persist"
        );
    }

    #[test]
    fn corrupted_quota_file_is_quarantined_and_ignored() {
        let tempdir = tempfile::tempdir().expect("create tempdir should succeed");
        let quota_file = tempdir.path().join("billing").join("quotas.json");
        std::fs::create_dir_all(
            quota_file
                .parent()
                .expect("quota file should always have parent"),
        )
        .expect("create parent should succeed");
        std::fs::write(&quota_file, b"not-json-payload")
            .expect("write corrupted payload should succeed");

        let service = BillingService::new_with_persistence(
            BillingQuotaConfig::default(),
            Some(quota_file.clone()),
        );
        let quota = service.quota_of(3001);
        assert_eq!(
            quota.message_per_minute, 0,
            "service should fall back to default quota on corruption"
        );

        let corrupt_backup = std::path::PathBuf::from(format!("{}.corrupt", quota_file.display()));
        assert!(
            corrupt_backup.exists(),
            "corrupted payload should be quarantined"
        );
        assert!(
            !quota_file.exists(),
            "original corrupted file should be moved away"
        );
    }

    #[test]
    fn unsupported_store_version_is_quarantined_and_ignored() {
        let tempdir = tempfile::tempdir().expect("create tempdir should succeed");
        let quota_file = tempdir.path().join("billing").join("quotas.json");
        std::fs::create_dir_all(
            quota_file
                .parent()
                .expect("quota file should always have parent"),
        )
        .expect("create parent should succeed");
        std::fs::write(
            &quota_file,
            r#"{
  "version": 999,
  "quotas": [
    {
      "app_id": 5001,
      "message_per_minute": 1,
      "upload_bytes_per_day": 10,
      "supergroup_total": 1,
      "disabled_features": ["messages.edit"]
    }
  ]
}"#,
        )
        .expect("write unsupported version payload should succeed");

        let service = BillingService::new_with_persistence(
            BillingQuotaConfig::default(),
            Some(quota_file.clone()),
        );
        let quota = service.quota_of(5001);
        assert_eq!(
            quota.message_per_minute, 0,
            "unsupported version should be ignored and use default"
        );

        let corrupt_backup = std::path::PathBuf::from(format!("{}.corrupt", quota_file.display()));
        assert!(
            corrupt_backup.exists(),
            "unsupported version payload should be quarantined"
        );
        assert!(
            !quota_file.exists(),
            "original unsupported version file should be moved away"
        );
    }

    #[test]
    fn tier_default_quota_free() {
        let q = BillingTier::Free.default_quota();
        assert_eq!(q.message_per_minute, 30);
        assert_eq!(q.upload_bytes_per_day, 50 * 1024 * 1024);
        assert_eq!(q.supergroup_total, 5);
        assert!(
            q.disabled_features.contains("messages.schedule"),
            "free tier should disable messages.schedule"
        );
    }

    #[test]
    fn tier_default_quota_pro() {
        let q = BillingTier::Pro.default_quota();
        assert_eq!(q.message_per_minute, 300);
        assert_eq!(q.supergroup_total, 50);
        assert!(
            q.disabled_features.is_empty(),
            "pro tier should have no disabled features"
        );
    }

    #[test]
    fn tier_default_quota_enterprise() {
        let q = BillingTier::Enterprise.default_quota();
        assert_eq!(q.message_per_minute, 0, "enterprise has unlimited messages");
        assert_eq!(q.upload_bytes_per_day, 0, "enterprise has unlimited upload");
        assert_eq!(q.supergroup_total, 0, "enterprise has unlimited groups");
    }

    #[test]
    fn set_tier_applies_preset_quota() {
        let service = BillingService::new(BillingQuotaConfig::default());
        service.set_tier(5001, BillingTier::Pro);
        assert_eq!(service.tier_of(5001), BillingTier::Pro);
        let quota = service.quota_of(5001);
        assert_eq!(quota.message_per_minute, 300);
        assert_eq!(quota.supergroup_total, 50);
    }

    #[test]
    fn set_tier_custom_does_not_overwrite_quota() {
        let service = BillingService::new(BillingQuotaConfig::default());
        // 先设置自定义配额
        service.set_quota(
            5002,
            BillingQuotaConfig {
                message_per_minute: 999,
                upload_bytes_per_day: 111,
                supergroup_total: 42,
                disabled_features: HashSet::new(),
            },
        );
        // 设置 Custom tier 不应覆盖配额
        service.set_tier(5002, BillingTier::Custom);
        assert_eq!(service.tier_of(5002), BillingTier::Custom);
        let quota = service.quota_of(5002);
        assert_eq!(
            quota.message_per_minute, 999,
            "custom tier should preserve existing quota"
        );
    }

    #[test]
    fn tier_of_defaults_to_free() {
        let service = BillingService::new(BillingQuotaConfig::default());
        assert_eq!(service.tier_of(9999), BillingTier::Free);
    }

    #[test]
    fn list_tier_entries() {
        let service = BillingService::new(BillingQuotaConfig::default());
        service.set_tier(6001, BillingTier::Pro);
        service.set_tier(6002, BillingTier::Enterprise);
        let entries = service.list_tier_entries();
        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn tier_from_str_name_roundtrip() {
        for tier in [
            BillingTier::Free,
            BillingTier::Pro,
            BillingTier::Enterprise,
            BillingTier::Custom,
        ] {
            let parsed = BillingTier::from_str_name(tier.as_str());
            assert_eq!(parsed, Some(tier));
        }
        assert_eq!(BillingTier::from_str_name("unknown"), None);
    }

    #[test]
    fn tier_upgrade_overwrites_quota() {
        let service = BillingService::new(BillingQuotaConfig::default());
        service.set_tier(7001, BillingTier::Free);
        assert_eq!(service.quota_of(7001).message_per_minute, 30);

        service.set_tier(7001, BillingTier::Enterprise);
        assert_eq!(service.tier_of(7001), BillingTier::Enterprise);
        assert_eq!(
            service.quota_of(7001).message_per_minute,
            0,
            "upgrade to enterprise should set unlimited"
        );
    }
}
