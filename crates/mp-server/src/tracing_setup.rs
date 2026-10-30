//! Tracing 日志设置模块
//!
//! 配置 tracing 日志记录，支持：
//! - 控制台输出
//! - 文件输出（日志滚动）
//! - JSON 格式日志
//! - 环境变量过滤
//! - OpenTelemetry OTLP 导出（需启用 `otel` feature）

use std::path::Path;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::{
    fmt::{self, format::FmtSpan},
    layer::SubscriberExt,
    util::SubscriberInitExt,
    EnvFilter,
};

/// 日志配置
// The otel_* fields are read only by the `otel` exporter path; the struct shape stays the same across features.
#[cfg_attr(not(feature = "otel"), allow(dead_code))]
#[derive(Debug, Clone)]
pub struct LogConfig {
    /// 日志级别 (trace, debug, info, warn, error)
    pub level: String,
    /// 日志目录
    pub directory: String,
    /// 日志文件前缀
    pub file_prefix: String,
    /// 是否启用控制台输出
    pub console_enabled: bool,
    /// 是否启用文件输出
    pub file_enabled: bool,
    /// 是否使用 JSON 格式
    pub json_format: bool,
    /// 日志滚动策略: daily, hourly, minutely, never
    pub rotation: String,
    /// 是否启用 OpenTelemetry OTLP 导出
    pub otel_enabled: bool,
    /// OTLP 导出端点 (例如 http://localhost:4317)
    pub otel_endpoint: String,
    /// OTLP 服务名称
    pub otel_service_name: String,
    /// OTLP resource attributes，格式同 OTEL_RESOURCE_ATTRIBUTES。
    pub otel_resource_attributes: String,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            level: "info".to_string(),
            directory: "./logs".to_string(),
            file_prefix: "backend".to_string(),
            console_enabled: true,
            file_enabled: true,
            json_format: false,
            rotation: "daily".to_string(),
            otel_enabled: false,
            otel_endpoint: "http://localhost:4317".to_string(),
            otel_service_name: "mp-server".to_string(),
            otel_resource_attributes: "service.namespace=mp-platform,deployment.environment=dev"
                .to_string(),
        }
    }
}

/// 获取日志滚动策略
fn get_rotation(rotation: &str) -> Rotation {
    match rotation.to_lowercase().as_str() {
        "hourly" => Rotation::HOURLY,
        "minutely" => Rotation::MINUTELY,
        "never" => Rotation::NEVER,
        _ => Rotation::DAILY,
    }
}

/// 初始化 OpenTelemetry OTLP tracer provider
///
/// 需要启用 `otel` feature 才可使用。
/// 返回 tracer 供构建 tracing_opentelemetry layer。
///
/// OTLP 端点通过环境变量 `OTEL_EXPORTER_OTLP_ENDPOINT` 配置，
/// opentelemetry-otlp 库会自动读取。
#[cfg(feature = "otel")]
fn init_otel_tracer(
    config: &LogConfig,
) -> Result<opentelemetry_sdk::trace::SdkTracer, Box<dyn std::error::Error>> {
    use opentelemetry::trace::TracerProvider;
    use opentelemetry_otlp::SpanExporter;
    use opentelemetry_sdk::Resource;

    // 确保端点环境变量已设置（opentelemetry-otlp 自动读取）
    if std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT").is_err() {
        std::env::set_var("OTEL_EXPORTER_OTLP_ENDPOINT", &config.otel_endpoint);
    }
    if std::env::var("OTEL_RESOURCE_ATTRIBUTES").is_err() {
        std::env::set_var("OTEL_RESOURCE_ATTRIBUTES", &config.otel_resource_attributes);
    }

    let exporter = SpanExporter::builder().with_tonic().build()?;

    let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder()
        .with_batch_exporter(exporter)
        .with_resource(
            Resource::builder()
                .with_service_name(config.otel_service_name.clone())
                .build(),
        )
        .build();

    let tracer = provider.tracer("im-backend");
    let _ = OTEL_PROVIDER.set(provider);

    Ok(tracer)
}

#[cfg(feature = "otel")]
fn build_optional_otel_tracer(config: &LogConfig) -> Option<opentelemetry_sdk::trace::SdkTracer> {
    if !config.otel_enabled {
        return None;
    }

    match init_otel_tracer(config) {
        Ok(tracer) => {
            eprintln!(
                "OpenTelemetry OTLP exporter enabled: endpoint={}, service={}",
                config.otel_endpoint, config.otel_service_name
            );
            Some(tracer)
        }
        Err(e) => {
            eprintln!("Failed to initialize OpenTelemetry: {e}");
            None
        }
    }
}

/// 初始化 tracing 日志系统
///
/// # Arguments
/// * `config` - 日志配置
///
/// # Returns
/// * `Result<(), Box<dyn std::error::Error>>` - 初始化结果
pub fn init_tracing(config: &LogConfig) -> Result<(), Box<dyn std::error::Error>> {
    // 创建日志目录
    if config.file_enabled {
        let log_dir = Path::new(&config.directory);
        if !log_dir.exists() {
            std::fs::create_dir_all(log_dir)?;
        }
    }

    // 创建环境过滤器
    let env_filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new(&config.level)
            .add_directive("hyper=warn".parse().unwrap())
            .add_directive("mio=warn".parse().unwrap())
            .add_directive("want=warn".parse().unwrap())
    });

    // 基础订阅者
    let registry = tracing_subscriber::registry().with(env_filter);

    // 可选的 OpenTelemetry 层
    #[cfg(feature = "otel")]
    let otel_layer = build_optional_otel_tracer(config)
        .map(|tracer| tracing_opentelemetry::layer().with_tracer(tracer));

    #[cfg(not(feature = "otel"))]
    let otel_layer: Option<tracing_subscriber::layer::Identity> = None;

    let registry = registry.with(otel_layer);

    // 根据配置添加不同的层
    match (
        config.console_enabled,
        config.file_enabled,
        config.json_format,
    ) {
        // 控制台 + 文件 + JSON
        (true, true, true) => {
            let file_appender = RollingFileAppender::new(
                get_rotation(&config.rotation),
                &config.directory,
                &config.file_prefix,
            );
            let (non_blocking, _guard) = tracing_appender::non_blocking(file_appender);

            // 保存 guard 以防止日志丢失
            std::mem::forget(_guard);

            registry
                .with(fmt::layer().with_span_events(FmtSpan::CLOSE))
                .with(fmt::layer().json().with_writer(non_blocking))
                .init();
        }
        // 控制台 + 文件 + 普通格式
        (true, true, false) => {
            let file_appender = RollingFileAppender::new(
                get_rotation(&config.rotation),
                &config.directory,
                &config.file_prefix,
            );
            let (non_blocking, _guard) = tracing_appender::non_blocking(file_appender);

            std::mem::forget(_guard);

            registry
                .with(fmt::layer().with_span_events(FmtSpan::CLOSE))
                .with(fmt::layer().with_ansi(false).with_writer(non_blocking))
                .init();
        }
        // 仅控制台
        (true, false, _) => {
            registry
                .with(fmt::layer().with_span_events(FmtSpan::CLOSE))
                .init();
        }
        // 仅文件 + JSON
        (false, true, true) => {
            let file_appender = RollingFileAppender::new(
                get_rotation(&config.rotation),
                &config.directory,
                &config.file_prefix,
            );
            let (non_blocking, _guard) = tracing_appender::non_blocking(file_appender);

            std::mem::forget(_guard);

            registry
                .with(fmt::layer().json().with_writer(non_blocking))
                .init();
        }
        // 仅文件 + 普通格式
        (false, true, false) => {
            let file_appender = RollingFileAppender::new(
                get_rotation(&config.rotation),
                &config.directory,
                &config.file_prefix,
            );
            let (non_blocking, _guard) = tracing_appender::non_blocking(file_appender);

            std::mem::forget(_guard);

            registry
                .with(fmt::layer().with_ansi(false).with_writer(non_blocking))
                .init();
        }
        // 无输出（不应该发生）
        (false, false, _) => {
            registry.init();
        }
    }

    tracing::info!(
        target: "backend",
        level = %config.level,
        directory = %config.directory,
        file_enabled = config.file_enabled,
        console_enabled = config.console_enabled,
        json_format = config.json_format,
        otel_enabled = config.otel_enabled,
        "Tracing initialized"
    );

    Ok(())
}

/// 关闭 OpenTelemetry exporter，刷新所有待发送的 trace 数据
///
/// 应在应用退出前调用。
#[cfg(feature = "otel")]
pub fn shutdown_otel() {
    if let Some(provider) = OTEL_PROVIDER.get() {
        if let Err(e) = provider.shutdown() {
            eprintln!("Failed to shutdown OpenTelemetry provider: {e:?}");
        }
    }
}

#[cfg(feature = "otel")]
static OTEL_PROVIDER: std::sync::OnceLock<opentelemetry_sdk::trace::SdkTracerProvider> =
    std::sync::OnceLock::new();

/// 从环境变量和配置文件加载日志配置
pub fn load_log_config_from_env() -> LogConfig {
    LogConfig {
        level: std::env::var("RUST_LOG").unwrap_or_else(|_| "info".to_string()),
        directory: std::env::var("LOG_DIRECTORY").unwrap_or_else(|_| "./logs".to_string()),
        file_prefix: std::env::var("LOG_FILE_PREFIX").unwrap_or_else(|_| "backend".to_string()),
        console_enabled: std::env::var("LOG_CONSOLE_ENABLED")
            .map(|v| v.to_lowercase() == "true")
            .unwrap_or(true),
        file_enabled: std::env::var("LOG_FILE_ENABLED")
            .map(|v| v.to_lowercase() == "true")
            .unwrap_or(true),
        json_format: std::env::var("LOG_JSON_FORMAT")
            .map(|v| v.to_lowercase() == "true")
            .unwrap_or(false),
        rotation: std::env::var("LOG_ROTATION").unwrap_or_else(|_| "daily".to_string()),
        otel_enabled: std::env::var("OTEL_ENABLED")
            .or_else(|_| std::env::var("LOG_OTEL_ENABLED"))
            .map(|v| v.to_lowercase() == "true")
            .unwrap_or(false),
        otel_endpoint: std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
            .unwrap_or_else(|_| "http://localhost:4317".to_string()),
        otel_service_name: std::env::var("OTEL_SERVICE_NAME")
            .or_else(|_| std::env::var("LOG_OTEL_SERVICE_NAME"))
            .unwrap_or_else(|_| "mp-server".to_string()),
        otel_resource_attributes: std::env::var("OTEL_RESOURCE_ATTRIBUTES").unwrap_or_else(|_| {
            "service.namespace=mp-platform,deployment.environment=dev".to_string()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config() {
        let config = LogConfig::default();
        assert_eq!(config.level, "info");
        assert_eq!(config.directory, "./logs");
        assert!(config.console_enabled);
        assert!(config.file_enabled);
        assert_eq!(config.otel_service_name, "mp-server");
        assert!(config
            .otel_resource_attributes
            .contains("service.namespace=mp-platform"));
    }

    #[test]
    fn test_get_rotation() {
        assert!(matches!(get_rotation("daily"), Rotation::DAILY));
        assert!(matches!(get_rotation("hourly"), Rotation::HOURLY));
        assert!(matches!(get_rotation("minutely"), Rotation::MINUTELY));
        assert!(matches!(get_rotation("never"), Rotation::NEVER));
        assert!(matches!(get_rotation("unknown"), Rotation::DAILY));
    }

    #[test]
    fn load_log_config_supports_log_otel_env_names() {
        std::env::set_var("LOG_OTEL_ENABLED", "true");
        std::env::set_var("LOG_OTEL_SERVICE_NAME", "mp-server-test");
        std::env::set_var("OTEL_EXPORTER_OTLP_ENDPOINT", "http://otel-collector:4317");
        std::env::set_var(
            "OTEL_RESOURCE_ATTRIBUTES",
            "deployment.environment=test,service.namespace=mp-platform",
        );
        std::env::remove_var("OTEL_ENABLED");
        std::env::remove_var("OTEL_SERVICE_NAME");

        let config = load_log_config_from_env();

        assert!(config.otel_enabled);
        assert_eq!(config.otel_service_name, "mp-server-test");
        assert_eq!(config.otel_endpoint, "http://otel-collector:4317");
        assert_eq!(
            config.otel_resource_attributes,
            "deployment.environment=test,service.namespace=mp-platform"
        );

        std::env::remove_var("LOG_OTEL_ENABLED");
        std::env::remove_var("LOG_OTEL_SERVICE_NAME");
        std::env::remove_var("OTEL_EXPORTER_OTLP_ENDPOINT");
        std::env::remove_var("OTEL_RESOURCE_ATTRIBUTES");
    }

    #[cfg(feature = "otel")]
    #[test]
    fn otel_layer_failure_degrades_to_none() {
        let config = LogConfig {
            otel_enabled: true,
            otel_endpoint: "not a valid otlp endpoint".to_string(),
            console_enabled: false,
            file_enabled: false,
            ..LogConfig::default()
        };

        let layer = build_optional_otel_tracer(&config);

        assert!(layer.is_none());
    }
}
