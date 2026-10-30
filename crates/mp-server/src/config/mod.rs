//! 应用配置模块
//!
//! 支持从配置文件和环境变量加载配置

pub mod production;

use serde::Deserialize;
use std::sync::OnceLock;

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

/// 应用配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// 服务器配置
    pub server: ServerConfig,
    /// 数据库配置
    pub database: DatabaseConfig,
    /// JWT 配置
    pub jwt: JwtConfig,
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
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            server: ServerConfig::default(),
            database: DatabaseConfig::default(),
            jwt: JwtConfig::default(),
            cors: CorsConfig::default(),
            audit: AuditConfig::default(),
            analytics: AnalyticsConfig::default(),
            monitoring: MonitoringConfig::default(),
            i18n: I18nConfig::default(),
            websocket: WebSocketConfig::default(),
            filesystem: FileSystemConfig::default(),
        }
    }
}

impl AppConfig {
    /// 从配置文件和环境变量加载配置
    pub fn load() -> Result<Self, config::ConfigError> {
        let run_mode = std::env::var("RUN_MODE").unwrap_or_else(|_| "development".into());

        let config = config::Config::builder()
            // 默认配置
            .add_source(config::File::with_name("config/default").required(false))
            // 环境特定配置
            .add_source(config::File::with_name(&format!("config/{}", run_mode)).required(false))
            // 本地覆盖（不提交到 git）
            .add_source(config::File::with_name("config/local").required(false))
            // 环境变量覆盖（前缀 APP_）
            .add_source(config::Environment::with_prefix("APP").separator("__"))
            .build()?;

        config.try_deserialize()
    }
}

/// 服务器配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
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
    pub url: String,
    pub backend: String,
    pub max_connections: u32,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            url: std::env::var("DATABASE_URL")
                .unwrap_or_else(|_| "postgres://localhost/uakweb".into()),
            backend: std::env::var("DATABASE_BACKEND").unwrap_or_else(|_| "diesel".into()),
            max_connections: 10,
        }
    }
}

/// JWT 配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct JwtConfig {
    pub secret: String,
    pub access_expires_in: u64,
    pub refresh_expires_in: u64,
}

impl Default for JwtConfig {
    fn default() -> Self {
        Self {
            secret: std::env::var("JWT_SECRET")
                .unwrap_or_else(|_| "change-me-in-production".into()),
            access_expires_in: std::env::var("JWT_ACCESS_EXPIRES_IN")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(3600),
            refresh_expires_in: std::env::var("JWT_REFRESH_EXPIRES_IN")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(604800),
        }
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
        let backend = std::env::var("AUDIT_LOG_BACKEND").unwrap_or_else(|_| "none".into());
        Self {
            enabled: backend != "none" && backend != "disabled",
            backend,
            quickwit: QuickwitConfig::default(),
            file: FileLogConfig::default(),
        }
    }
}

impl AuditConfig {
    /// 检查是否启用
    pub fn is_enabled(&self) -> bool {
        self.enabled && self.backend != "none" && self.backend != "disabled"
    }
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
}

impl Default for AnalyticsConfig {
    fn default() -> Self {
        let backend = std::env::var("ANALYTICS_BACKEND").unwrap_or_else(|_| "none".into());
        Self {
            enabled: backend != "none" && backend != "disabled",
            backend,
            duckdb: DuckDbConfig::default(),
            clickhouse: ClickHouseConfig::default(),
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

/// DuckDB 配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct DuckDbConfig {
    pub path: String,
}

impl Default for DuckDbConfig {
    fn default() -> Self {
        Self {
            path: std::env::var("DUCKDB_PATH").unwrap_or_else(|_| "./data/analytics.duckdb".into()),
        }
    }
}

/// ClickHouse 配置
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ClickHouseConfig {
    pub url: String,
    pub database: String,
}

impl Default for ClickHouseConfig {
    fn default() -> Self {
        Self {
            url: std::env::var("CLICKHOUSE_URL").unwrap_or_else(|_| "http://localhost:8123".into()),
            database: "analytics".into(),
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
pub enum StorageModeConfig {
    /// 本地存储
    Local,
    /// 代理 S3 (服务端转发)
    ProxyS3,
    /// 直接 S3 (客户端直连)
    DirectS3,
}

impl Default for StorageModeConfig {
    fn default() -> Self {
        Self::Local
    }
}

/// 存储桶策略
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BucketPolicy {
    /// 公开访问
    Public,
    /// 私有访问 (需要认证)
    Private,
}

impl Default for BucketPolicy {
    fn default() -> Self {
        Self::Private
    }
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
    pub access_key: String,
    /// 访问密钥
    pub secret_key: String,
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
            access_key: std::env::var("S3_ACCESS_KEY").unwrap_or_default(),
            secret_key: std::env::var("S3_SECRET_KEY").unwrap_or_default(),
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
        assert!(!config.audit.is_enabled());
        assert!(!config.analytics.is_enabled());
    }

    #[test]
    fn test_audit_enabled() {
        let mut config = AuditConfig::default();
        config.enabled = true;
        config.backend = "quickwit".into();
        assert!(config.is_enabled());

        config.backend = "none".into();
        assert!(!config.is_enabled());
    }
}
