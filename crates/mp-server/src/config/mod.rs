//! 应用配置模块
//!
//! 支持从配置文件和环境变量加载配置

pub mod adapters;
pub mod production;

use mp_observability::types::Secret;
use serde::Deserialize;
use std::collections::HashMap;
use std::num::{NonZeroU16, NonZeroU32};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use crate::security::kms::{KmsEnvelope, KmsEnvelopeError, LocalKmsEnvelope};
use mp_kernel::kms::vault::VaultTransit;

/// 全局配置实例
static CONFIG: OnceLock<AppConfig> = OnceLock::new();

/// 获取全局配置
pub fn get_config() -> &'static AppConfig {
    CONFIG.get_or_init(|| {
        AppConfig::load().unwrap_or_else(|e| {
            log::warn!("Failed to load config file, using defaults: {}", e);
            AppConfig::default()
        })
    })
}

/// 用启动时已加载的配置初始化全局实例（main.rs 第一步之后调用；已初始化则返回 false）
pub fn init_config(config: AppConfig) -> bool {
    CONFIG.set(config).is_ok()
}

/// Resolves the shared cache keyspace from the loaded configuration and effective run mode.
#[cfg(any(
    feature = "redis-cache",
    feature = "search-typesense",
    feature = "search-meilisearch"
))]
pub fn redis_cache_keyspace(
) -> Result<mp_infra::cache::CacheKeyspace, mp_infra::cache::CachePolicyError> {
    use mp_infra::cache::{CacheKeyspace, CachePolicyError};
    use std::env::{var, VarError};

    let Some(config) = CONFIG.get() else {
        return CacheKeyspace::from_env();
    };
    let mode = var("RUN_MODE").or_else(|error| match error {
        VarError::NotPresent => Ok("development".into()),
        _ => Err(CachePolicyError::InvalidPrefix),
    })?;
    CacheKeyspace::new(&mode, config.redis.key_prefix.as_deref())
}

/// 应用配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
#[derive(Default)]
pub struct AppConfig {
    /// Selection of each platform adapter.
    pub adapters: adapters::AdaptersConfig,
    /// Physical namespace of the platform cache.
    pub redis: RedisNamespaceConfig,
    /// 服务器配置
    pub server: ServerConfig,
    /// 数据库配置
    pub database: DatabaseConfig,
    /// JWT 配置
    pub jwt: JwtConfig,
    /// Dependencies of the independently signed console authentication runtime.
    pub console_auth: ConsoleAuthConfig,
    /// Wrapping key provider for platform secrets.
    pub kms: KmsConfig,
    /// CORS 配置
    pub cors: CorsConfig,
    /// 审计日志配置
    pub audit: AuditConfig,
    /// 分析数据配置
    pub analytics: AnalyticsConfig,
    /// 监控配置
    pub monitoring: MonitoringConfig,
    /// 国际化配置
    pub i18n: I18nConfig,
    /// WebSocket 配置
    pub websocket: WebSocketConfig,
    /// 文件系统配置
    pub filesystem: FileSystemConfig,
    /// Public origin and credential for MP-served signed file transfers.
    pub storage_transfer: StorageTransferConfig,
    /// 进程角色与实例数（`MP_ROLE`、`MP_INSTANCE_COUNT`，services/mp-server.md §4）
    pub runtime: RuntimeConfig,
    /// 搜索引擎选择（`SEARCH_ENGINE`，ids-time-config.md §3）
    pub search: SearchSelectConfig,
    /// 分发面（`HOST_SIGN_WINDOW_SECS`）
    pub dist: DistConfig,
    /// OAuth authority and issuer configuration.
    pub oauth: OauthConfig,
    /// Native verification-code notification gateways.
    pub native_otp_delivery: NativeOtpDeliveryConfig,
    /// 后台 worker 框架（`WORKER_*`，services/mp-server.md §8 / §11）
    pub worker: WorkerConfig,
    /// 优雅关停（`SHUTDOWN_*`，services/mp-server.md §10）
    pub shutdown: ShutdownConfig,
}

/// Flat environment names of ids-time-config.md §3 / services/mp-server.md §11 and the config key each one sets.
/// They form a layer between `config/local.toml` and `APP__*`, so `APP__RUNTIME__ROLE` still wins over `MP_ROLE`.
pub const ENV_ALIASES: &[(&str, &str)] = &[
    ("MP_ROLE", "runtime.role"),
    ("MP_INSTANCE_COUNT", "runtime.instance_count"),
    ("JWT_SECRET_DEV", "jwt.console.secret_dev"),
    ("JWT_SECRET_TENANT", "jwt.console.secret_tenant"),
    ("JWT_SECRET_OPS", "jwt.console.secret_ops"),
    ("CONSOLE_THROTTLE_KEY", "console_auth.throttle_key"),
    (
        "CONSOLE_CAPTCHA_VERIFY_URL",
        "console_auth.captcha_verify_url",
    ),
    (
        "CONSOLE_CAPTCHA_VERIFY_BEARER",
        "console_auth.captcha_verify_bearer",
    ),
    ("KMS_BACKEND", "kms.backend"),
    ("KMS_LOCAL_KEY_FILE", "kms.local_key_file"),
    ("KMS_VAULT_ADDR", "kms.vault_addr"),
    ("KMS_VAULT_TOKEN", "kms.vault_token"),
    ("KMS_VAULT_MOUNT", "kms.vault_mount"),
    ("KMS_VAULT_NAMESPACE", "kms.vault_namespace"),
    ("KMS_VAULT_CA_FILE", "kms.vault_ca_file"),
    (
        "DEVICE_CERT_SIGNING_KEY_REF",
        "kms.device_cert_signing_key_ref",
    ),
    ("KMS_HOST_KEY_WRAP_REF", "kms.host_key_wrap_ref"),
    ("KMS_CONSOLE_MFA_WRAP_REF", "kms.console_mfa_wrap_ref"),
    ("KMS_TENANT_KEY_WRAP_REF", "kms.tenant_key_wrap_ref"),
    (
        "KMS_PUSH_CREDENTIAL_WRAP_REF",
        "kms.push_credential_wrap_ref",
    ),
    (
        "PLATFORM_AUTH_BASE_DOMAIN",
        "oauth.platform_auth_base_domain",
    ),
    ("OAUTH_SIGNING_KEY_REF", "oauth.signing_key_ref"),
    ("NATIVE_OTP_EMAIL_URL", "native_otp_delivery.email_url"),
    ("NATIVE_OTP_SMS_URL", "native_otp_delivery.sms_url"),
    ("NATIVE_OTP_DELIVERY_BEARER", "native_otp_delivery.bearer"),
    ("STORAGE_BACKEND", "adapters.storage.backend"),
    ("CACHE_BACKEND", "adapters.cache.backend"),
    ("REDIS_KEY_PREFIX", "redis.key_prefix"),
    ("MQ_BACKEND", "adapters.mq.backend"),
    ("SEARCH_ENGINE", "adapters.search.backend"),
    ("SEARCH_URL", "search.url"),
    ("SEARCH_API_KEY", "search.api_key"),
    ("SEARCH_INDEX_PREFIX", "search.index_prefix"),
    ("SEARCH_INDEXER_BATCH", "search.indexer_batch"),
    ("SEARCH_MAX_ATTEMPTS", "search.max_attempts"),
    (
        "SEARCH_OLD_INDEX_RETENTION_HOURS",
        "search.old_index_retention_hours",
    ),
    ("ANALYTICS_BACKEND", "adapters.analytics.backend"),
    ("AUDIT_BACKEND", "adapters.audit.backend"),
    ("ANALYTICS_DUCKDB_DIR", "analytics.duckdb.directory"),
    ("ANALYTICS_FLUSH_BATCH", "analytics.flush_batch"),
    (
        "ANALYTICS_OUTBOX_RETENTION_DAYS",
        "analytics.outbox_retention_days",
    ),
    ("CLICKHOUSE_URL", "analytics.clickhouse.url"),
    ("CLICKHOUSE_DATABASE", "analytics.clickhouse.database"),
    ("CLICKHOUSE_USER", "analytics.clickhouse.user"),
    ("CLICKHOUSE_PASSWORD", "analytics.clickhouse.password"),
    ("CLICKHOUSE_CLUSTER", "analytics.clickhouse.cluster"),
    ("HOST_SIGN_WINDOW_SECS", "dist.host_sign_window_secs"),
    ("HOST_SIG_REPLAY_TTL_SECS", "dist.host_sig_replay_ttl_secs"),
    ("MANIFEST_TOKEN_TTL_DAYS", "dist.manifest_token_ttl_days"),
    (
        "MANIFEST_TOKEN_OVERLAP_DAYS",
        "dist.manifest_token_overlap_days",
    ),
    ("DIST_MANIFEST_RPM_PER_TOKEN", "dist.manifest_rpm_per_token"),
    ("DIST_MANIFEST_RPM_PER_IP", "dist.manifest_rpm_per_ip"),
    ("DIST_MANIFEST_RPM_PER_HOST", "dist.manifest_rpm_per_host"),
    (
        "DIST_LAUNCH_CHECK_RPM_PER_DEVICE",
        "dist.launch_check_rpm_per_device",
    ),
    ("LAUNCH_TICKET_TTL_HOURS", "dist.launch_ticket_ttl_hours"),
    ("TRUSTED_PROXIES", "dist.trusted_proxies"),
    ("MANIFEST_CDN_BASE", "dist.manifest_cdn_base"),
    ("CDN_SIGN_KEY_REF", "dist.cdn_sign_key_ref"),
    (
        "CDN_SIGN_KEY_ENVELOPE_FILE",
        "dist.cdn_sign_key_envelope_file",
    ),
    ("PACKAGE_BUCKET", "dist.package_bucket"),
    ("WORKER_LEASE_TTL_SECS", "worker.lease_ttl_secs"),
    ("WORKER_BATCH_LIMIT", "worker.batch_limit"),
    ("SHUTDOWN_DRAIN_SECS", "shutdown.drain_secs"),
    ("SHUTDOWN_TIMEOUT_SECS", "shutdown.timeout_secs"),
];

impl AppConfig {
    /// 从配置文件和环境变量加载配置（进程环境，`config/` 相对当前目录）
    pub fn load() -> Result<Self, config::ConfigError> {
        let env: HashMap<String, String> = std::env::vars().collect();
        Self::load_from(Path::new("config"), &env)
    }

    /// Layered load, later layers win (ids-time-config.md §3):
    /// `{dir}/default.toml` → `{dir}/{RUN_MODE}.toml` (default `development`) → `{dir}/local.toml` →
    /// flat aliases ([`ENV_ALIASES`]) → `APP__*` (separator `__`). Missing files are skipped.
    pub fn load_from(
        dir: &Path,
        env: &HashMap<String, String>,
    ) -> Result<Self, config::ConfigError> {
        let run_mode = env
            .get("RUN_MODE")
            .cloned()
            .unwrap_or_else(|| "development".into());
        let file = |name: &str| {
            config::File::from(dir.join(name))
                .format(config::FileFormat::Toml)
                .required(false)
        };

        let mut aliases: config::Map<String, String> = ENV_ALIASES
            .iter()
            .filter_map(|(var, key)| env.get(*var).map(|v| (key.replace('.', "__"), v.clone())))
            .collect();
        if env.contains_key("AUDIT_BACKEND") {
            // A flat backend selection enables audit at the same precedence as the selection.
            aliases.insert("audit__enabled".into(), "true".into());
        }
        let app_env: config::Map<String, String> = env
            .iter()
            .filter(|(k, _)| k.starts_with("APP__"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        let config = config::Config::builder()
            // 默认配置
            .add_source(adapters::SelectorLayer(file("default.toml")))
            // 环境特定配置
            .add_source(adapters::SelectorLayer(file(&format!("{run_mode}.toml"))))
            // 本地覆盖（不提交到 git）
            .add_source(adapters::SelectorLayer(file("local.toml")))
            // 扁平环境变量别名（MP_ROLE 等）
            .add_source(
                config::Environment::default()
                    .separator("__")
                    .source(Some(aliases)),
            )
            // 环境变量覆盖（前缀 APP__）
            .add_source(adapters::SelectorLayer(
                config::Environment::with_prefix("APP")
                    .separator("__")
                    .source(Some(app_env)),
            ))
            .build()?;

        let mut app: Self = config
            .clone()
            .try_deserialize()
            .map_err(|error| DistConfig::credential_setting_error(&config).unwrap_or(error))?;
        if app.server.worker_max_blocking_threads == Some(0) {
            return Err(config::ConfigError::Message(
                "server.worker_max_blocking_threads must be greater than zero".into(),
            ));
        }
        adapters::apply_selectors(&config, &mut app);
        app.jwt.console.signing_keys()?;
        app.search.validate_worker_settings()?;
        app.analytics.outbox.validate()?;
        if app
            .redis
            .key_prefix
            .as_deref()
            .is_some_and(|prefix| prefix.trim().is_empty())
        {
            return Err(config::ConfigError::Message(
                "REDIS_KEY_PREFIX must not be empty".into(),
            ));
        }
        Ok(app)
    }
}

/// Optional override for the platform's environment-scoped Redis namespace.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RedisNamespaceConfig {
    /// Prefix replacing `mp:` on logical cache keys and channels.
    pub key_prefix: Option<String>,
}

/// Configuration for the secret envelope provider.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct KmsConfig {
    /// An explicitly selected provider. Omitted until a consumer requires KMS.
    pub backend: Option<String>,
    /// A binary 32-byte key file for the development backend.
    pub local_key_file: Option<PathBuf>,
    /// Vault origin, authentication, mount and optional TLS trust root.
    pub vault_addr: Option<String>,
    pub vault_token: Option<Secret<String>>,
    pub vault_mount: Option<String>,
    pub vault_namespace: Option<String>,
    pub vault_ca_file: Option<PathBuf>,
    /// KMS reference used to open host HMAC key envelopes.
    pub host_key_wrap_ref: Option<String>,
    /// KMS reference used to seal and open console TOTP seeds.
    pub console_mfa_wrap_ref: Option<String>,
    /// KMS reference used to protect stable tenant derivation keys.
    pub tenant_key_wrap_ref: Option<String>,
    /// KMS reference used to protect host push provider credentials.
    pub push_credential_wrap_ref: Option<String>,
    /// Reference of the key used to sign platform device certificates.
    pub device_cert_signing_key_ref: Option<String>,
}

/// Platform defaults used to resolve the tenant's OAuth issuer.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct OauthConfig {
    /// Base DNS domain for tenants without an active custom issuer domain.
    pub platform_auth_base_domain: Option<String>,
    /// Development RSA PEM reference. Vault obtains versioned references from the issuer key table.
    pub signing_key_ref: Option<String>,
}

/// Outbound service endpoints and credential for native account verification codes.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct NativeOtpDeliveryConfig {
    /// HTTP endpoint for email notifications.
    pub email_url: Option<String>,
    /// HTTP endpoint for SMS notifications.
    pub sms_url: Option<String>,
    /// Bearer credential presented to both trusted gateways.
    pub bearer: Option<Secret<String>>,
}

/// Deployment settings for password admission and CAPTCHA verification.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ConsoleAuthConfig {
    /// Stable HMAC material shared by every console server, independent of JWT key rotation.
    pub throttle_key: Option<Secret<String>>,
    /// Verification endpoint of the configured CAPTCHA gateway.
    pub captcha_verify_url: Option<String>,
    /// Service credential used to call the gateway.
    pub captcha_verify_bearer: Option<Secret<String>>,
}

impl KmsConfig {
    /// Configures OAuth identity signing without loading or logging private production key material.
    #[cfg(feature = "miniapp-sdk-oauth")]
    pub fn open_oauth_identity_signer(
        &self,
        run_mode: &str,
        local_reference: Option<&str>,
    ) -> Result<Option<crate::surfaces::IdTokenRuntime>, KmsEnvelopeError> {
        use std::{fs::File, io::Read};
        use zeroize::Zeroizing;

        if self.backend.as_deref() == Some("vault") {
            return Ok(Some(crate::surfaces::IdTokenRuntime::vault(
                self.open_vault(run_mode)?,
            )));
        }
        let Some(reference) = local_reference else {
            return Ok(None);
        };
        if self.backend.as_deref() != Some("local") || run_mode != "development" {
            return Err(KmsEnvelopeError::LocalForbidden);
        }
        let path = reference
            .strip_prefix("local:")
            .filter(|path| !path.is_empty())
            .ok_or(KmsEnvelopeError::InvalidLocalKeyFile)?;
        const PEM_LIMIT: usize = 16 * 1024;
        let mut pem = Zeroizing::new(Vec::new());
        File::open(path)
            .and_then(|file| file.take((PEM_LIMIT + 1) as u64).read_to_end(&mut pem))
            .map_err(|_| KmsEnvelopeError::InvalidLocalKeyFile)?;
        if pem.len() > PEM_LIMIT {
            return Err(KmsEnvelopeError::InvalidLocalKeyFile);
        }
        crate::surfaces::IdTokenRuntime::local(run_mode, reference, &pem)
            .map(Some)
            .ok_or(KmsEnvelopeError::InvalidLocalKeyFile)
    }

    /// Opens the shared wrapping and signing transport for an explicitly selected Vault backend.
    fn open_vault(&self, run_mode: &str) -> Result<VaultTransit, KmsEnvelopeError> {
        let address = self
            .vault_addr
            .as_deref()
            .ok_or(KmsEnvelopeError::InvalidVaultConfiguration)?;
        let token = self
            .vault_token
            .as_ref()
            .ok_or(KmsEnvelopeError::InvalidVaultConfiguration)?;
        VaultTransit::new(
            run_mode,
            address,
            token.expose(),
            self.vault_mount.as_deref(),
            self.vault_namespace.as_deref(),
            self.vault_ca_file.as_deref(),
        )
    }

    /// Opens an explicitly configured certificate key for local verification and issue.
    #[cfg(feature = "diesel-backend")]
    pub fn open_device_certificate_key(
        &self,
        run_mode: &str,
    ) -> Result<Option<crate::security::kms::LocalDeviceCertificateSigningKey>, KmsEnvelopeError>
    {
        let Some(reference) = self.device_cert_signing_key_ref.as_deref() else {
            return Ok(None);
        };
        if self.backend.as_deref() != Some("local") {
            return Err(KmsEnvelopeError::BackendUnavailable);
        }
        let path = reference
            .strip_prefix("local:")
            .filter(|path| !path.is_empty())
            .ok_or(KmsEnvelopeError::InvalidLocalCertificateKeyFile)?;
        crate::security::kms::LocalDeviceCertificateSigningKey::from_file(run_mode, Path::new(path))
            .map(Some)
    }

    /// Opens the configured device certificate signer before the Auth listener starts.
    #[cfg(feature = "diesel-backend")]
    pub async fn open_configured_device_certificate_key(
        &self,
        run_mode: &str,
    ) -> Result<Option<Arc<dyn crate::security::kms::DeviceCertificateSigningKey>>, KmsEnvelopeError>
    {
        if self.backend.as_deref() == Some("vault") {
            let Some(reference) = self.device_cert_signing_key_ref.as_deref() else {
                return Ok(None);
            };
            let signer = crate::security::kms::VaultDeviceCertificateSigningKey::open(
                self.open_vault(run_mode)?,
                reference,
            )
            .await?;
            return Ok(Some(Arc::new(signer)));
        }
        Ok(self
            .open_device_certificate_key(run_mode)?
            .map(|key| Arc::new(key) as Arc<dyn crate::security::kms::DeviceCertificateSigningKey>))
    }

    /// Loads a selected KMS and rejects unsupported configurations at startup.
    pub fn open(&self, run_mode: &str) -> Result<Option<Arc<dyn KmsEnvelope>>, KmsEnvelopeError> {
        match self.backend.as_deref() {
            None => Ok(None),
            Some("local") if run_mode != "development" => Err(KmsEnvelopeError::LocalForbidden),
            Some("local") => {
                let path = self
                    .local_key_file
                    .as_deref()
                    .ok_or(KmsEnvelopeError::InvalidLocalKeyFile)?;
                Ok(Some(Arc::new(LocalKmsEnvelope::from_file(run_mode, path)?)))
            }
            Some("vault") => Ok(Some(Arc::new(self.open_vault(run_mode)?))),
            Some(_) => Err(KmsEnvelopeError::BackendUnavailable),
        }
    }
}

/// 进程角色配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct RuntimeConfig {
    /// `MP_ROLE`：`all | api | worker | im | auth`，逗号多值（解析见 `crate::roles`）
    pub role: String,
    /// `MP_INSTANCE_COUNT`：同角色实例数；Redis 不可用时内存限流阈值 = 全局 / 本值（f2 design.md 决策 10）
    pub instance_count: u32,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            role: "all".into(),
            instance_count: 1,
        }
    }
}

/// Maximum rows the search worker may lock and deliver in one tick.
pub const SEARCH_INDEXER_MAX_BATCH: usize = 500;
/// Default number of failed projection attempts before dead-lettering.
pub const SEARCH_INDEXER_DEFAULT_ATTEMPTS: i32 = 10;
/// Minimum rollback window for a replaced physical search index.
pub const SEARCH_MIN_RETIRED_INDEX_HOURS: i32 = 24;

/// 搜索引擎选择及进程使用的引擎连接配置。
#[derive(Clone, Deserialize)]
#[serde(default)]
pub struct SearchSelectConfig {
    /// `SEARCH_ENGINE`：`none | typesense | meilisearch`
    pub engine: String,
    /// `SEARCH_URL`：搜索引擎的 HTTP(S) 基础地址。
    pub url: Option<Secret<String>>,
    /// `SEARCH_API_KEY`：访问引擎的 API key。
    pub api_key: Option<Secret<String>>,
    /// `SEARCH_INDEX_PREFIX` overrides the environment-scoped namespace.
    pub index_prefix: Option<String>,
    indexer_batch: usize,
    max_attempts: i32,
    old_index_retention_hours: i32,
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    #[serde(flatten)]
    options: crate::search::config::SearchConfig,
}

impl std::fmt::Debug for SearchSelectConfig {
    /// Omits the selected engine's endpoint and credentials.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SearchSelectConfig")
            .field("engine", &self.engine)
            .finish_non_exhaustive()
    }
}

impl Default for SearchSelectConfig {
    fn default() -> Self {
        Self {
            engine: "none".into(),
            url: None,
            api_key: None,
            index_prefix: None,
            indexer_batch: SEARCH_INDEXER_MAX_BATCH,
            max_attempts: SEARCH_INDEXER_DEFAULT_ATTEMPTS,
            old_index_retention_hours: SEARCH_MIN_RETIRED_INDEX_HOURS,
            #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
            options: Default::default(),
        }
    }
}

impl SearchSelectConfig {
    /// Resolves the same validated index namespace for serving and projecting search documents.
    pub fn projection_prefix(&self, mode: &str) -> std::io::Result<String> {
        let prefix = self.index_prefix.clone().unwrap_or_else(|| {
            let namespace = match mode {
                "development" => "dev",
                "production" => "prod",
                other => other,
            };
            format!("mp_{namespace}_")
        });
        if prefix.is_empty()
            || !prefix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid SEARCH_INDEX_PREFIX",
            ));
        }
        Ok(prefix)
    }

    /// Returns the bounded number of outbox rows selected per tick.
    pub fn indexer_batch(&self) -> usize {
        self.indexer_batch
    }

    /// Returns the attempt count at which a failed projection is dead-lettered.
    pub fn indexer_max_attempts(&self) -> i32 {
        self.max_attempts
    }

    /// Returns the rollback window of an index retired by a successful rebuild.
    pub fn old_index_retention_hours(&self) -> i32 {
        self.old_index_retention_hours
    }

    /// Rejects settings that violate the search worker limits before opening any dependencies.
    fn validate_worker_settings(&self) -> Result<(), config::ConfigError> {
        if !(1..=SEARCH_INDEXER_MAX_BATCH).contains(&self.indexer_batch) {
            return Err(config::ConfigError::Message(format!(
                "SEARCH_INDEXER_BATCH must be between 1 and {SEARCH_INDEXER_MAX_BATCH}"
            )));
        }
        if self.max_attempts < 1 {
            return Err(config::ConfigError::Message(
                "SEARCH_MAX_ATTEMPTS must be positive".into(),
            ));
        }
        if self.old_index_retention_hours < SEARCH_MIN_RETIRED_INDEX_HOURS {
            return Err(config::ConfigError::Message(format!(
                "SEARCH_OLD_INDEX_RETENTION_HOURS must be at least {SEARCH_MIN_RETIRED_INDEX_HOURS}"
            )));
        }
        Ok(())
    }

    /// Resolves the selected adapter's settings, with explicit runtime overrides applied last.
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    pub async fn client(
        &self,
        backend: crate::search::config::SearchBackend,
    ) -> crate::search::error::SearchResult<crate::search::client::SearchClient> {
        crate::search::client::SearchClient::configured(
            self.options.clone(),
            backend,
            self.url.as_ref().map(|value| value.expose().as_str()),
            self.api_key.as_ref().map(|value| value.expose().as_str()),
        )
        .await
    }
}

/// 分发面配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct DistConfig {
    /// `HOST_SIGN_WINDOW_SECS`：宿主签名时间窗（秒）
    pub host_sign_window_secs: u64,
    /// Time to retain an accepted request signature for duplicate detection.
    pub host_sig_replay_ttl_secs: u64,
    /// Lifetime in 24-hour days of each newly issued manifest token.
    pub manifest_token_ttl_days: NonZeroU16,
    /// Maximum remaining lifetime in 24-hour days for a previous token after rotation.
    pub manifest_token_overlap_days: u16,
    /// Requests per minute for each verified manifest token.
    pub manifest_rpm_per_token: u32,
    /// Requests per minute for each source address on the manifest route.
    pub manifest_rpm_per_ip: u32,
    /// Aggregate manifest requests per minute for each verified host.
    pub manifest_rpm_per_host: u32,
    /// Requests per minute for each verified launch device.
    pub launch_check_rpm_per_device: NonZeroU32,
    /// Lifetime in hours of each newly issued launch ticket.
    pub launch_ticket_ttl_hours: NonZeroU16,
    /// Comma-separated IP addresses of proxies allowed to forward client addresses.
    pub trusted_proxies: String,
    /// `MANIFEST_CDN_BASE`：清单下载使用的 CDN 基础目录。
    pub manifest_cdn_base: Option<String>,
    /// `CDN_SIGN_KEY_REF`：交给 KMS 的签名密钥引用。
    pub cdn_sign_key_ref: Option<String>,
    /// `CDN_SIGN_KEY_ENVELOPE_FILE`：KMS 封装后的签名密钥文件。
    pub cdn_sign_key_envelope_file: Option<PathBuf>,
    /// `PACKAGE_BUCKET`：存储回退时签发安装包链接的桶。
    pub package_bucket: String,
}

impl Default for DistConfig {
    fn default() -> Self {
        Self {
            host_sign_window_secs: 300,
            host_sig_replay_ttl_secs: Self::HOST_SIG_REPLAY_TTL_SECS,
            manifest_token_ttl_days: Self::MANIFEST_TOKEN_TTL_DAYS,
            manifest_token_overlap_days: Self::MANIFEST_TOKEN_OVERLAP_DAYS,
            manifest_rpm_per_token: Self::MANIFEST_TOKEN_RPM,
            manifest_rpm_per_ip: Self::MANIFEST_IP_RPM,
            manifest_rpm_per_host: Self::MANIFEST_HOST_RPM,
            launch_check_rpm_per_device: Self::LAUNCH_CHECK_DEVICE_RPM,
            launch_ticket_ttl_hours: Self::LAUNCH_TICKET_TTL_HOURS,
            trusted_proxies: String::new(),
            manifest_cdn_base: None,
            cdn_sign_key_ref: None,
            cdn_sign_key_envelope_file: None,
            package_bucket: "mp-packages".into(),
        }
    }
}

impl DistConfig {
    /// Default replay marker lifetime for a 300-second window on either side of now.
    pub const HOST_SIG_REPLAY_TTL_SECS: u64 = 600;
    /// Default lifetime of a new manifest token in 24-hour days.
    pub const MANIFEST_TOKEN_TTL_DAYS: NonZeroU16 = NonZeroU16::new(30).unwrap();
    /// Default maximum remaining lifetime after rotation in 24-hour days.
    pub const MANIFEST_TOKEN_OVERLAP_DAYS: u16 = 7;
    /// Default per-token manifest allowance in a rolling minute.
    pub const MANIFEST_TOKEN_RPM: u32 = 60;
    /// Default per-IP manifest allowance in a rolling minute.
    pub const MANIFEST_IP_RPM: u32 = 1_200;
    /// Default per-host manifest allowance in a rolling minute.
    pub const MANIFEST_HOST_RPM: u32 = 20_000;
    /// Default per-device launch allowance in a rolling minute.
    pub const LAUNCH_CHECK_DEVICE_RPM: NonZeroU32 = NonZeroU32::new(30).unwrap();
    /// Default lifetime of a new launch ticket in hours.
    pub const LAUNCH_TICKET_TTL_HOURS: NonZeroU16 = NonZeroU16::new(24).unwrap();

    /// Adds the distribution key to deserialization errors from nonzero numeric types.
    fn credential_setting_error(config: &config::Config) -> Option<config::ConfigError> {
        /// Distinguishes an omitted value, which has a default, from an invalid override.
        fn key_error<'de, T: Deserialize<'de>>(
            config: &config::Config,
            key: &str,
        ) -> Option<config::ConfigError> {
            match config.get::<T>(key) {
                Ok(_) | Err(config::ConfigError::NotFound(_)) => None,
                Err(error) => Some(config::ConfigError::Message(format!("{key}: {error}"))),
            }
        }

        key_error::<NonZeroU16>(config, "dist.manifest_token_ttl_days")
            .or_else(|| key_error::<u16>(config, "dist.manifest_token_overlap_days"))
            .or_else(|| key_error::<NonZeroU16>(config, "dist.launch_ticket_ttl_hours"))
            .or_else(|| key_error::<NonZeroU32>(config, "dist.launch_check_rpm_per_device"))
    }
}

/// 后台 worker 框架配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct WorkerConfig {
    /// `WORKER_LEASE_TTL_SECS`：租约 TTL（秒），每 TTL/3 续约
    pub lease_ttl_secs: u64,
    /// `WORKER_BATCH_LIMIT`：单轮有界批上限
    pub batch_limit: u32,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            lease_ttl_secs: 30,
            batch_limit: 1000,
        }
    }
}

/// 优雅关停配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ShutdownConfig {
    /// `SHUTDOWN_DRAIN_SECS`：`ready=false` 后等待 LB 摘流的秒数
    pub drain_secs: u64,
    /// `SHUTDOWN_TIMEOUT_SECS`：HTTP 在途请求等待上限（秒）
    pub timeout_secs: u64,
}

impl Default for ShutdownConfig {
    fn default() -> Self {
        Self {
            drain_secs: 5,
            timeout_secs: 15,
        }
    }
}

/// 服务器配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    /// Optional maximum for the blocking task pool of each Actix HTTP worker.
    pub worker_max_blocking_threads: Option<usize>,
    /// 平台默认 app_id（多租户 IM 数据隔离标识）
    /// 单租户部署可保持默认值 0；多租户部署需在配置文件中设置
    pub default_app_id: i64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: std::env::var("SERVER_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
            port: std::env::var("SERVER_PORT")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(8080),
            worker_max_blocking_threads: None,
            default_app_id: std::env::var("DEFAULT_APP_ID")
                .ok()
                .and_then(|s| s.parse().ok())
                .filter(|value| *value > 0)
                .unwrap_or(1),
        }
    }
}

/// 获取平台默认 app_id
///
/// 从全局配置 `[server] default_app_id` 读取,
/// 也可通过环境变量 `APP__SERVER__DEFAULT_APP_ID` 或 `DEFAULT_APP_ID` 覆盖。
/// 单租户部署默认为 1，避免生产读写落入无租户 app_id=0 分区。
pub fn get_default_app_id() -> i64 {
    let configured = get_config().server.default_app_id;
    if configured > 0 {
        configured
    } else {
        1
    }
}

/// 数据库配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct DatabaseConfig {
    pub url: Secret<String>,
    pub backend: String,
    pub max_connections: u32,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            url: std::env::var("DATABASE_URL")
                .unwrap_or_else(|_| "postgres://localhost/mp".into())
                .into(),
            backend: std::env::var("DATABASE_BACKEND").unwrap_or_else(|_| "diesel".into()),
            max_connections: 10,
        }
    }
}

/// JWT 配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct JwtConfig {
    pub secret: Secret<String>,
    pub access_expires_in: u64,
    pub refresh_expires_in: u64,
    /// Independent keys for the three platform console audiences.
    pub console: ConsoleJwtConfig,
}

impl Default for JwtConfig {
    fn default() -> Self {
        Self {
            secret: std::env::var("JWT_SECRET")
                .unwrap_or_else(|_| "change-me-in-production".into())
                .into(),
            access_expires_in: std::env::var("JWT_ACCESS_EXPIRES_IN")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(3600),
            refresh_expires_in: std::env::var("JWT_REFRESH_EXPIRES_IN")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(604800),
            console: ConsoleJwtConfig::default(),
        }
    }
}

/// Independent signing keys, injected by the deployment secret provider.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ConsoleJwtConfig {
    secret_dev: Option<Secret<String>>,
    secret_tenant: Option<Secret<String>>,
    secret_ops: Option<Secret<String>>,
}

impl ConsoleJwtConfig {
    /// Returns the configured Dev, Tenant and Ops keys after enforcing separation and length.
    pub(crate) fn signing_keys(&self) -> Result<Option<[&str; 3]>, config::ConfigError> {
        let entries = [
            ("JWT_SECRET_DEV", self.secret_dev.as_ref()),
            ("JWT_SECRET_TENANT", self.secret_tenant.as_ref()),
            ("JWT_SECRET_OPS", self.secret_ops.as_ref()),
        ];
        if entries.iter().all(|(_, key)| key.is_none()) {
            return Ok(None);
        }
        let mut keys = [""; 3];
        for (index, (name, key)) in entries.into_iter().enumerate() {
            let key = key.map(|key| key.expose().as_str()).ok_or_else(|| {
                config::ConfigError::Message(format!("{name} must be configured"))
            })?;
            if key.len() < 32 || key.trim().is_empty() {
                return Err(config::ConfigError::Message(format!(
                    "{name} must contain at least 32 bytes of signing material"
                )));
            }
            if keys[..index].contains(&key) {
                return Err(config::ConfigError::Message(format!(
                    "{name} must differ from the other console keys"
                )));
            }
            keys[index] = key;
        }
        Ok(Some(keys))
    }
}

/// CORS 配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct CorsConfig {
    pub allowed_origins: Vec<String>,
    pub allowed_methods: Vec<String>,
    pub allowed_headers: Vec<String>,
    pub supports_credentials: bool,
    pub max_age: u64,
}

impl Default for CorsConfig {
    fn default() -> Self {
        let origins = std::env::var("CORS_ALLOWED_ORIGINS")
            .unwrap_or_else(|_| "http://localhost:5555,http://localhost:3000".into());

        Self {
            allowed_origins: origins.split(',').map(|s| s.trim().to_string()).collect(),
            allowed_methods: vec![
                "GET".into(),
                "POST".into(),
                "PUT".into(),
                "DELETE".into(),
                "OPTIONS".into(),
            ],
            allowed_headers: vec![
                "authorization".into(),
                "accept".into(),
                "content-type".into(),
                "x-platform-id".into(),
                "x-tenant-id".into(),
            ],
            supports_credentials: true,
            max_age: 3600,
        }
    }
}

/// 审计日志配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct AuditConfig {
    /// 是否启用审计日志
    pub enabled: bool,
    /// 后端类型: quickwit, file, database
    pub backend: String,
    /// Quickwit 配置
    pub quickwit: QuickwitConfig,
    /// 文件日志配置
    pub file: FileLogConfig,
}

impl Default for AuditConfig {
    fn default() -> Self {
        let backend = default_audit_backend();
        Self {
            enabled: !audit_backend_disabled(&backend),
            backend,
            quickwit: QuickwitConfig::default(),
            file: FileLogConfig::default(),
        }
    }
}

/// PostgreSQL builds audit to the database unless a deployment explicitly selects another mode.
fn default_audit_backend() -> String {
    std::env::var("AUDIT_LOG_BACKEND").unwrap_or_else(|_| {
        if cfg!(feature = "diesel-backend") {
            "db"
        } else {
            "none"
        }
        .into()
    })
}

impl AuditConfig {
    /// 检查是否启用
    pub fn is_enabled(&self) -> bool {
        self.enabled && !audit_backend_disabled(&self.backend)
    }
}

/// Recognizes the legacy spellings that deliberately disable auditing.
fn audit_backend_disabled(backend: &str) -> bool {
    backend.is_empty()
        || backend.eq_ignore_ascii_case("none")
        || backend.eq_ignore_ascii_case("disabled")
}

/// Quickwit 配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct QuickwitConfig {
    pub url: String,
    pub index: String,
    /// 批量写入大小
    pub batch_size: usize,
    /// 刷新间隔（秒）
    pub flush_interval: u64,
}

impl Default for QuickwitConfig {
    fn default() -> Self {
        Self {
            url: std::env::var("QUICKWIT_URL").unwrap_or_else(|_| "http://localhost:7280".into()),
            index: std::env::var("QUICKWIT_INDEX").unwrap_or_else(|_| "audit-logs".into()),
            batch_size: 100,
            flush_interval: 5,
        }
    }
}

/// 文件日志配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct FileLogConfig {
    pub path: String,
    /// 单文件最大大小（MB）
    pub max_size_mb: u64,
    /// 保留天数
    pub retention_days: u32,
}

impl Default for FileLogConfig {
    fn default() -> Self {
        Self {
            path: "./logs/audit".into(),
            max_size_mb: 100,
            retention_days: 90,
        }
    }
}

/// 分析数据配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct AnalyticsConfig {
    /// 是否启用分析
    pub enabled: bool,
    /// 后端类型: duckdb, clickhouse
    pub backend: String,
    /// DuckDB 配置
    pub duckdb: DuckDbConfig,
    /// ClickHouse 配置
    pub clickhouse: ClickHouseConfig,
    /// Batch and retention policy shared by both PostgreSQL outbox workers.
    #[serde(flatten)]
    pub outbox: AnalyticsOutboxConfig,
}

impl Default for AnalyticsConfig {
    fn default() -> Self {
        let backend = std::env::var("ANALYTICS_BACKEND").unwrap_or_else(|_| "none".into());
        Self {
            enabled: backend != "none" && backend != "disabled",
            backend,
            duckdb: DuckDbConfig::default(),
            clickhouse: ClickHouseConfig::default(),
            outbox: AnalyticsOutboxConfig::default(),
        }
    }
}

impl AnalyticsConfig {
    /// 检查是否启用
    #[allow(dead_code)]
    pub fn is_enabled(&self) -> bool {
        self.enabled && self.backend != "none" && self.backend != "disabled"
    }
}

/// Upper bound on the number of analytics events selected in one worker tick.
pub(crate) const ANALYTICS_OUTBOX_MAX_BATCH: usize = 1_000;
/// Minimum number of days acknowledged analytics events must remain recoverable.
pub(crate) const ANALYTICS_OUTBOX_MIN_RETENTION_DAYS: u16 = 7;

/// Policy for cleaning the durable PostgreSQL queue after successful analytics delivery.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default)]
pub struct AnalyticsOutboxConfig {
    #[serde(deserialize_with = "deserialize_config_number")]
    flush_batch: usize,
    #[serde(deserialize_with = "deserialize_config_number")]
    outbox_retention_days: u16,
}

/// Preserves the configuration loader's numeric coercion inside flattened sections.
fn deserialize_config_number<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    config::Value::deserialize(deserializer)?
        .try_deserialize()
        .map_err(serde::de::Error::custom)
}

impl Default for AnalyticsOutboxConfig {
    /// Keeps the existing batch maximum and seven-day retention defaults.
    fn default() -> Self {
        Self {
            flush_batch: ANALYTICS_OUTBOX_MAX_BATCH,
            outbox_retention_days: ANALYTICS_OUTBOX_MIN_RETENTION_DAYS,
        }
    }
}

impl AnalyticsOutboxConfig {
    /// Returns the number of due rows the flusher can select per tick.
    pub fn flush_batch(&self) -> usize {
        self.flush_batch
    }

    /// Returns the minimum age for deleting flushed rows or their partitions.
    pub fn retention_days(&self) -> u16 {
        self.outbox_retention_days
    }

    /// Rejects batch sizes and retention windows outside the outbox contract.
    fn validate(&self) -> Result<(), config::ConfigError> {
        if !(1..=ANALYTICS_OUTBOX_MAX_BATCH).contains(&self.flush_batch) {
            return Err(config::ConfigError::Message(format!(
                "ANALYTICS_FLUSH_BATCH must be between 1 and {ANALYTICS_OUTBOX_MAX_BATCH}"
            )));
        }
        if self.outbox_retention_days < ANALYTICS_OUTBOX_MIN_RETENTION_DAYS {
            return Err(config::ConfigError::Message(format!(
                "ANALYTICS_OUTBOX_RETENTION_DAYS must be at least {ANALYTICS_OUTBOX_MIN_RETENTION_DAYS}"
            )));
        }
        Ok(())
    }
}

/// DuckDB 配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct DuckDbConfig {
    pub path: String,
    pub directory: String,
}

impl Default for DuckDbConfig {
    fn default() -> Self {
        Self {
            path: std::env::var("DUCKDB_PATH").unwrap_or_else(|_| "./data/analytics.duckdb".into()),
            directory: "data/analytics".into(),
        }
    }
}

/// ClickHouse 配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ClickHouseConfig {
    pub url: String,
    pub database: String,
    pub user: String,
    pub password: Secret<String>,
    pub cluster: Option<String>,
}

impl Default for ClickHouseConfig {
    fn default() -> Self {
        Self {
            url: std::env::var("CLICKHOUSE_URL").unwrap_or_else(|_| "http://localhost:8123".into()),
            database: "analytics".into(),
            user: "default".into(),
            password: String::new().into(),
            cluster: None,
        }
    }
}

/// 国际化配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct I18nConfig {
    pub default_locale: String,
    pub supported_locales: Vec<String>,
}

impl Default for I18nConfig {
    fn default() -> Self {
        Self {
            default_locale: std::env::var("DEFAULT_LOCALE").unwrap_or_else(|_| "zh-CN".into()),
            supported_locales: vec!["zh-CN".into(), "en-US".into(), "ja-JP".into()],
        }
    }
}

/// WebSocket 配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct WebSocketConfig {
    pub max_connections: usize,
    pub heartbeat_interval: u64,
    pub timeout: u64,
    pub message_size_limit: usize,
}

impl Default for WebSocketConfig {
    fn default() -> Self {
        Self {
            max_connections: 10000,
            heartbeat_interval: 30,
            timeout: 60,
            message_size_limit: 65536,
        }
    }
}

/// 监控配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct MonitoringConfig {
    pub enabled: bool,
    pub metrics_path: String,
}

impl Default for MonitoringConfig {
    fn default() -> Self {
        Self {
            enabled: std::env::var("MONITORING_ENABLED")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(true),
            metrics_path: std::env::var("MONITORING_METRICS_PATH")
                .unwrap_or_else(|_| "/metrics".to_string()),
        }
    }
}

// ============================================================================
// 文件系统配置
// ============================================================================

/// 存储模式
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum StorageModeConfig {
    /// 本地存储
    #[default]
    Local,
    /// 代理 S3 (服务端转发)
    ProxyS3,
    /// 直接 S3 (客户端直连)
    DirectS3,
}

impl StorageModeConfig {
    /// Returns the platform selector name used in configuration and environment variables.
    pub fn backend_name(&self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::ProxyS3 => "proxy_s3",
            Self::DirectS3 => "direct_s3",
        }
    }

    /// Resolves the documented storage adapter names.
    pub fn from_backend(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "local" => Some(Self::Local),
            "proxy_s3" => Some(Self::ProxyS3),
            "direct_s3" => Some(Self::DirectS3),
            _ => None,
        }
    }
}

/// 存储桶策略
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum BucketPolicy {
    /// 公开访问
    Public,
    /// 私有访问 (需要认证)
    #[default]
    Private,
}

/// 存储桶配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BucketConfig {
    /// 桶名称
    pub name: String,
    /// 访问策略
    pub policy: BucketPolicy,
}

impl Default for BucketConfig {
    fn default() -> Self {
        Self {
            name: "default".into(),
            policy: BucketPolicy::Private,
        }
    }
}

/// 本地存储配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct LocalStorageConfig {
    /// 存储基础路径
    pub base_path: String,
    /// 存储桶配置
    pub buckets: Vec<BucketConfig>,
}

impl Default for LocalStorageConfig {
    fn default() -> Self {
        Self {
            base_path: std::env::var("FS_LOCAL_BASE_PATH").unwrap_or_else(|_| "./uploads".into()),
            buckets: vec![
                BucketConfig {
                    name: "public".into(),
                    policy: BucketPolicy::Public,
                },
                BucketConfig {
                    name: "private".into(),
                    policy: BucketPolicy::Private,
                },
            ],
        }
    }
}

/// S3 存储配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct S3StorageConfig {
    /// S3 端点
    pub endpoint: String,
    /// 区域
    pub region: String,
    /// 访问密钥 ID
    pub access_key: Secret<String>,
    /// 访问密钥
    pub secret_key: Secret<String>,
    /// 存储桶配置
    pub buckets: Vec<BucketConfig>,
    /// 是否使用路径样式 (用于 MinIO 等)
    pub path_style: bool,
}

impl Default for S3StorageConfig {
    fn default() -> Self {
        Self {
            endpoint: std::env::var("S3_ENDPOINT")
                .unwrap_or_else(|_| "http://localhost:9000".into()),
            region: std::env::var("S3_REGION").unwrap_or_else(|_| "us-east-1".into()),
            access_key: std::env::var("S3_ACCESS_KEY").unwrap_or_default().into(),
            secret_key: std::env::var("S3_SECRET_KEY").unwrap_or_default().into(),
            buckets: vec![
                BucketConfig {
                    name: "public".into(),
                    policy: BucketPolicy::Public,
                },
                BucketConfig {
                    name: "private".into(),
                    policy: BucketPolicy::Private,
                },
            ],
            path_style: true,
        }
    }
}

/// 上传配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct UploadLimitsConfig {
    /// 单文件最大大小 (字节)
    pub max_file_size: u64,
    /// 允许的 MIME 类型 (支持通配符，如 "image/*")
    pub allowed_mime_types: Vec<String>,
    /// 分片上传阈值 (字节)
    pub multipart_threshold: u64,
    /// 分片大小 (字节)
    pub part_size: u64,
    /// 预签名 URL 过期时间 (秒)
    pub presigned_url_expires: u64,
    /// 上传超时时间 (秒)
    pub upload_timeout: u64,
}

impl Default for UploadLimitsConfig {
    fn default() -> Self {
        Self {
            // 100MB
            max_file_size: std::env::var("FS_MAX_FILE_SIZE")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(104_857_600),
            allowed_mime_types: vec![
                "image/*".into(),
                "video/*".into(),
                "audio/*".into(),
                "application/pdf".into(),
                "application/zip".into(),
                "application/x-rar-compressed".into(),
                "text/*".into(),
            ],
            // 5MB
            multipart_threshold: std::env::var("FS_MULTIPART_THRESHOLD")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(5_242_880),
            // 5MB
            part_size: std::env::var("FS_PART_SIZE")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(5_242_880),
            // 1小时
            presigned_url_expires: std::env::var("FS_PRESIGNED_URL_EXPIRES")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(3600),
            // 30分钟
            upload_timeout: 1800,
        }
    }
}

/// Settings for signed HTTP transfers served by the application.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct StorageTransferConfig {
    /// Public mp-server origin passed to clients in signed links.
    pub base_url: Option<String>,
    /// Shared signing secret for replicas serving this origin.
    pub signing_key: Option<Secret<String>>,
}

/// 文件系统配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct FileSystemConfig {
    /// 存储模式
    pub storage_mode: StorageModeConfig,
    /// 本地存储配置
    pub local: LocalStorageConfig,
    /// S3 存储配置
    pub s3: S3StorageConfig,
    /// 上传限制配置
    pub upload: UploadLimitsConfig,
}

impl Default for FileSystemConfig {
    fn default() -> Self {
        let storage_mode = std::env::var("FS_STORAGE_MODE")
            .map(|s| match s.to_lowercase().as_str() {
                "proxy_s3" => StorageModeConfig::ProxyS3,
                "direct_s3" => StorageModeConfig::DirectS3,
                _ => StorageModeConfig::Local,
            })
            .unwrap_or(StorageModeConfig::Local);

        Self {
            storage_mode,
            local: LocalStorageConfig::default(),
            s3: S3StorageConfig::default(),
            upload: UploadLimitsConfig::default(),
        }
    }
}

impl FileSystemConfig {
    /// 获取指定名称的桶配置
    pub fn get_bucket(&self, name: &str) -> Option<&BucketConfig> {
        match self.storage_mode {
            StorageModeConfig::Local => self.local.buckets.iter().find(|b| b.name == name),
            StorageModeConfig::ProxyS3 | StorageModeConfig::DirectS3 => {
                self.s3.buckets.iter().find(|b| b.name == name)
            }
        }
    }

    /// 检查 MIME 类型是否被允许
    pub fn is_mime_type_allowed(&self, mime_type: &str) -> bool {
        for pattern in &self.upload.allowed_mime_types {
            if pattern == "*" || pattern == "*/*" {
                return true;
            }
            if pattern.ends_with("/*") {
                let prefix = &pattern[..pattern.len() - 1];
                if mime_type.starts_with(prefix) {
                    return true;
                }
            } else if pattern == mime_type {
                return true;
            }
        }
        false
    }

    /// 检查文件大小是否在限制内
    pub fn is_file_size_allowed(&self, size: u64) -> bool {
        size <= self.upload.max_file_size
    }

    /// 检查是否应该使用分片上传
    #[allow(dead_code)]
    pub fn should_use_multipart(&self, size: u64) -> bool {
        size >= self.upload.multipart_threshold
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config() {
        let config = AppConfig::default();
        assert_eq!(config.server.port, 8080);
        let default_backend = if cfg!(feature = "diesel-backend") {
            "db"
        } else {
            "none"
        };
        assert_eq!(config.audit.backend, default_backend);
        assert_eq!(config.adapters.audit.backend, default_backend);
        assert_eq!(config.audit.is_enabled(), cfg!(feature = "diesel-backend"));
        assert!(!config.analytics.is_enabled());
    }

    fn write(dir: &Path, name: &str, body: &str) {
        std::fs::write(dir.join(name), body).expect("write config file");
    }

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn should_load_layers_in_order_when_env_overrides() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Each layer sets the keys of all later layers plus one key only it sets, so every
        // assertion below shows which layer won.
        write(
            dir.path(),
            "default.toml",
            "[server]\nport = 1001\n[worker]\nlease_ttl_secs = 11\nbatch_limit = 101\n\
             [shutdown]\ndrain_secs = 1\ntimeout_secs = 21\n[runtime]\nrole = \"all\"\n",
        );
        write(
            dir.path(),
            "staging.toml",
            "[worker]\nlease_ttl_secs = 12\nbatch_limit = 102\n[shutdown]\ndrain_secs = 2\n\
             [runtime]\nrole = \"api\"\n",
        );
        write(
            dir.path(),
            "development.toml",
            "[worker]\nlease_ttl_secs = 99\n",
        );
        write(
            dir.path(),
            "local.toml",
            "[worker]\nbatch_limit = 103\n[shutdown]\ndrain_secs = 3\n[runtime]\nrole = \"worker\"\n",
        );

        // Files only: default → RUN_MODE → local.
        let files_only =
            AppConfig::load_from(dir.path(), &env(&[("RUN_MODE", "staging")])).expect("load files");
        assert_eq!(files_only.server.port, 1001, "default.toml");
        assert_eq!(files_only.shutdown.timeout_secs, 21, "default.toml");
        assert_eq!(
            files_only.worker.lease_ttl_secs, 12,
            "RUN_MODE file over default"
        );
        assert_eq!(
            files_only.worker.batch_limit, 103,
            "local.toml over RUN_MODE file"
        );
        assert_eq!(
            files_only.shutdown.drain_secs, 3,
            "local.toml over RUN_MODE file"
        );
        assert_eq!(
            files_only.runtime.role, "worker",
            "local.toml over RUN_MODE file"
        );
        assert_eq!(files_only.dist.host_sign_window_secs, 300, "struct default");
        assert_eq!(files_only.dist.host_sig_replay_ttl_secs, 600);

        // Env on top: flat alias over local.toml, APP__ over the flat alias.
        let layered = AppConfig::load_from(
            dir.path(),
            &env(&[
                ("RUN_MODE", "staging"),
                ("MP_ROLE", "api,auth"),
                ("SHUTDOWN_DRAIN_SECS", "4"),
                ("APP__SHUTDOWN__DRAIN_SECS", "5"),
                ("APP__WORKER__BATCH_LIMIT", "104"),
                ("HOST_SIGN_WINDOW_SECS", "120"),
                ("HOST_SIG_REPLAY_TTL_SECS", "620"),
            ]),
        )
        .expect("load layered");
        assert_eq!(
            layered.worker.lease_ttl_secs, 12,
            "RUN_MODE file still visible"
        );
        assert_eq!(layered.worker.batch_limit, 104, "APP__ over local.toml");
        assert_eq!(layered.shutdown.drain_secs, 5, "APP__ over flat alias");
        assert_eq!(layered.runtime.role, "api,auth", "MP_ROLE over local.toml");
        assert_eq!(
            layered.dist.host_sign_window_secs, 120,
            "flat alias over default"
        );
        assert_eq!(layered.dist.host_sig_replay_ttl_secs, 620);

        // RUN_MODE defaults to development.
        let dev = AppConfig::load_from(dir.path(), &env(&[])).expect("load development");
        assert_eq!(
            dev.worker.lease_ttl_secs, 99,
            "development.toml when RUN_MODE unset"
        );
    }

    #[test]
    fn should_use_documented_defaults_when_no_layer_sets_new_keys() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cfg = AppConfig::load_from(dir.path(), &env(&[])).expect("load empty");
        assert_eq!(cfg.runtime.role, "all");
        assert_eq!(cfg.runtime.instance_count, 1);
        assert_eq!(cfg.search.engine, "none");
        assert_eq!(cfg.dist.host_sign_window_secs, 300);
        assert_eq!(cfg.worker.lease_ttl_secs, 30);
        assert_eq!(cfg.worker.batch_limit, 1000);
        assert_eq!(cfg.shutdown.drain_secs, 5);
        assert_eq!(cfg.shutdown.timeout_secs, 15);
    }

    #[test]
    fn should_parse_repo_config_files_when_loading_crate_config_dir() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("config");
        for mode in ["development", "production"] {
            let cfg = AppConfig::load_from(&dir, &env(&[("RUN_MODE", mode)]))
                .unwrap_or_else(|e| panic!("config/{mode}.toml: {e}"));
            assert_eq!(cfg.runtime.role, "all", "{mode}");
            assert!(crate::roles::RoleSet::parse(&cfg.runtime.role).is_ok());
        }
    }

    #[test]
    fn test_audit_enabled() {
        let mut config = AuditConfig {
            enabled: true,
            backend: "quickwit".into(),
            ..AuditConfig::default()
        };
        assert!(config.is_enabled());

        config.backend = "none".into();
        assert!(!config.is_enabled());
    }
}
