#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod api;
#[cfg(feature = "diesel-backend")]
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod async_job;
#[cfg(feature = "diesel-backend")]
mod audit_archive;
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod config;
#[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
mod console_runtime;
#[allow(unused_imports)]
// shared with the library (dead_code already allowed inside); the binary uses a subset
mod errors;
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod health;
#[cfg(feature = "diesel-backend")]
mod host_key_expirer;
#[allow(unused_imports)]
// shared with the library (dead_code already allowed inside); the binary uses a subset
mod i18n;
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod idempotency;
#[cfg(feature = "diesel-backend")]
mod oauth_revocation;
#[cfg(feature = "diesel-backend")]
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod outbox;
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod search;
#[cfg(any(
    feature = "diesel-backend",
    feature = "search-typesense",
    feature = "search-meilisearch"
))]
use mp_server::search_index;
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod pagination;
#[cfg(feature = "diesel-backend")]
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod partition_maintainer;
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod request_context;
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod revision;
mod shutdown;
#[allow(dead_code, unused_imports)]
mod startup;
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod surfaces;
#[cfg(feature = "diesel-backend")]
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod ttl_cleaner;
#[cfg(feature = "diesel-backend")]
mod upload_session_reaper;
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod version;
#[cfg(feature = "diesel-backend")]
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod worker;
// IM / updates / cluster / P2P: feature `im` (backend-copy-plan §4, ADR-0001)
#[cfg(feature = "im")]
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod messaging;
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod middleware;
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod models;
#[allow(unused_imports)]
// shared with the library (dead_code already allowed inside); the binary uses a subset
mod monitoring;
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod observability;
#[cfg(feature = "im")]
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod p2p;
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod roles;
#[allow(unused_imports)]
// shared with the library (dead_code already allowed inside); the binary uses a subset
mod security;
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod services;
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod storage;
#[cfg(feature = "im")]
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod updates;

#[cfg(feature = "diesel-backend")]
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod db;
#[cfg(feature = "diesel-backend")]
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod db_types;
#[cfg(feature = "diesel-backend")]
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod schema;
#[cfg(feature = "im")]
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod schema_im;

#[allow(unused_imports)]
// shared with the library (dead_code already allowed inside); the binary uses a subset
mod analytics;
#[allow(unused_imports)]
// shared with the library (dead_code already allowed inside); the binary uses a subset
mod audit;
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod cli;
#[cfg(feature = "im")]
use mp_im::cluster;
#[allow(unused_imports)]
// shared with the library (dead_code already allowed inside); the binary uses a subset
mod repository;

#[cfg(feature = "redis-cache")]
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod cache;

#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod mq;

#[cfg(feature = "diesel-backend")]
#[allow(dead_code, unused_imports)] // shared with the library; the binary uses a subset
mod migration_gate;
mod tracing_setup;
// Same unit-test database isolation as the library test binary (AB-H-26): main.rs recompiles the crate modules.
#[cfg(test)]
mod test_support;

mod im_bootstrap;

use actix_web::{web, App, HttpServer};
use casbin::{CoreApi, DefaultModel, Enforcer};
use clap::Parser;
use cli::commands::CommandExecutor;
use cli::{Cli, Commands};
use dotenvy::dotenv;
use std::env;
use std::fs::File;
use std::io::BufReader;
use std::io::ErrorKind;
use std::process::Command;
use std::sync::Arc;
use tokio::sync::RwLock;

use rustls::pki_types::CertificateDer;

fn collect_port_owners(port: u16) -> Vec<String> {
    let mut owners = Vec::new();
    let port_str = port.to_string();

    let lsof_output = Command::new("lsof")
        .args(["-nP", &format!("-iTCP:{}", port_str), "-sTCP:LISTEN"])
        .output();
    if let Ok(output) = lsof_output {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            owners.extend(
                stdout
                    .lines()
                    .skip(1)
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(ToOwned::to_owned),
            );
        }
    }
    if !owners.is_empty() {
        return owners;
    }

    let ss_output = Command::new("ss")
        .args(["-ltnp", &format!("sport = :{}", port_str)])
        .output();
    if let Ok(output) = ss_output {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            owners.extend(
                stdout
                    .lines()
                    .skip(1)
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(ToOwned::to_owned),
            );
        }
    }
    if !owners.is_empty() {
        return owners;
    }

    let netstat_output = Command::new("netstat").args(["-ltnp"]).output();
    if let Ok(output) = netstat_output {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            owners.extend(
                stdout
                    .lines()
                    .map(str::trim)
                    .filter(|line| line.contains(&format!(":{}", port_str)))
                    .map(ToOwned::to_owned),
            );
        }
    }

    owners
}

fn extract_owner_pids(owners: &[String]) -> Vec<u32> {
    let mut pids = Vec::new();
    for line in owners {
        if let Some(token) = line.split_whitespace().nth(1) {
            if let Ok(pid) = token.parse::<u32>() {
                pids.push(pid);
                continue;
            }
        }
        if let Some(idx) = line.find("pid=") {
            let digits = line[idx + 4..]
                .chars()
                .take_while(|ch| ch.is_ascii_digit())
                .collect::<String>();
            if let Ok(pid) = digits.parse::<u32>() {
                pids.push(pid);
            }
        }
    }

    pids.sort_unstable();
    pids.dedup();
    pids
}

fn build_port_release_hints(port: u16, owners: &[String]) -> Vec<String> {
    let inspect_cmd = format!("lsof -nP -iTCP:{} -sTCP:LISTEN", port);
    let mut hints = vec![inspect_cmd.clone()];

    let current_pid = std::process::id();
    let pids = extract_owner_pids(owners)
        .into_iter()
        .filter(|pid| *pid > 1 && *pid != current_pid)
        .collect::<Vec<_>>();

    if !pids.is_empty() {
        let pid_list = pids
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        hints.push(format!("kill -15 {}", pid_list));
        hints.push(format!("sleep 1 && {}", inspect_cmd));
        hints.push(format!("kill -9 {}  # 如仍占用再执行", pid_list));
    }

    hints
}

fn build_addr_in_use_error(host: &str, port: u16) -> std::io::Error {
    let owners = collect_port_owners(port);
    let owners_msg = if owners.is_empty() {
        "未检测到占用进程详情（可安装 lsof/ss/netstat 后重试）".to_string()
    } else {
        owners
            .iter()
            .map(|line| format!("  - {}", line))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let hints = build_port_release_hints(port, &owners);
    let hints_msg = hints
        .iter()
        .map(|line| format!("  - {}", line))
        .collect::<Vec<_>>()
        .join("\n");
    let message = format!(
        "监听地址被占用: {}:{}\n占用信息:\n{}\n建议命令:\n{}",
        host, port, owners_msg, hints_msg
    );
    log::error!("{}", message);
    std::io::Error::new(ErrorKind::AddrInUse, message)
}

/// Loads the gateway's TLS identity with an explicit provider, independent of dependency features.
fn load_tls_config(cert_path: &str, key_path: &str) -> std::io::Result<rustls::ServerConfig> {
    let cert_file = File::open(cert_path)?;
    let key_file = File::open(key_path)?;

    let mut cert_reader = BufReader::new(cert_file);
    let mut key_reader = BufReader::new(key_file);

    let cert_chain: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| {
            std::io::Error::new(ErrorKind::InvalidData, format!("invalid cert pem: {e}"))
        })?;

    if cert_chain.is_empty() {
        return Err(std::io::Error::new(
            ErrorKind::InvalidData,
            "no certificates found in TLS_CERT_PATH",
        ));
    }

    let key = match rustls_pemfile::private_key(&mut key_reader)
        .map_err(|e| std::io::Error::new(ErrorKind::InvalidData, format!("invalid key pem: {e}")))?
    {
        Some(k) => k,
        None => {
            return Err(std::io::Error::new(
                ErrorKind::InvalidData,
                "no private key found in TLS_KEY_PATH",
            ))
        }
    };

    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| std::io::Error::new(ErrorKind::InvalidInput, error))?
        .with_no_client_auth()
        .with_single_cert(cert_chain, key)
        .map_err(|e| {
            std::io::Error::new(ErrorKind::InvalidData, format!("invalid tls config: {e}"))
        })
}

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    // 加载环境变量
    dotenv().ok();

    // mp-server.md §3 step 3, moved first: config/default.toml → config/{RUN_MODE}.toml → config/local.toml →
    // flat aliases (MP_ROLE, …) → APP__*. A malformed layer stops startup instead of silently using defaults.
    let app_config = match config::AppConfig::load() {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("failed to load configuration: {e}");
            std::process::exit(1);
        }
    };
    config::init_config(app_config.clone());

    // mp-server.md §4: MP_ROLE decides surfaces and workers; an unknown role fails startup.
    let role_set = match roles::RoleSet::parse(&app_config.runtime.role) {
        Ok(set) => set,
        Err(e) => {
            eprintln!("startup failed: {e}");
            std::process::exit(2);
        }
    };

    // 解析命令行参数
    let cli = Cli::parse();
    let configured_run_mode = env::var_os("RUN_MODE");

    // `mp-server routes --json`：只组装路由、不连任何依赖，stdout 只有 JSON（f1 覆盖率报告读取）
    if let Some(Commands::Routes { json }) = &cli.command {
        let routes = surfaces::collect_routes(&surfaces::SurfaceChains::offline());
        if *json {
            println!("{routes}");
        } else {
            for r in routes.as_array().into_iter().flatten() {
                println!(
                    "{}\t{}",
                    r["surface"].as_str().unwrap_or(""),
                    r["id"].as_str().unwrap_or("")
                );
            }
        }
        return Ok(());
    }

    #[cfg(feature = "diesel-backend")]
    let seed_label = match &cli.command {
        Some(Commands::Seed { command }) => Some(match command {
            cli::SeedCommands::ConsoleDemo => "console demo seed",
            cli::SeedCommands::SampleApp { .. } => "sample app seed",
        }),
        _ => None,
    };
    #[cfg(not(feature = "diesel-backend"))]
    let seed_label: Option<&str> = None;

    // 设置日志级别并初始化 tracing
    env::set_var("RUST_LOG", &cli.log_level);

    // G-06: 设置全局 panic hook，结构化日志记录 panic 信息
    std::panic::set_hook(Box::new(|info| {
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            s.to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "unknown panic".to_string()
        };
        let location = info
            .location()
            .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let backtrace = std::backtrace::Backtrace::force_capture();
        eprintln!(
            "PANIC at {}: {}\nBacktrace:\n{}",
            location, payload, backtrace
        );
        // 同时尝试通过 tracing 输出（如果已初始化）
        log::error!(
            "PANIC at {}: {} | backtrace: {}",
            location,
            payload,
            backtrace
        );
    }));

    // 初始化 tracing 日志系统
    let mut log_config = tracing_setup::load_log_config_from_env();
    // Reserve stdout for the machine-readable seed receipt.
    if seed_label.is_some() {
        log_config.console_enabled = false;
    }
    if let Err(e) = tracing_setup::init_tracing(&log_config) {
        eprintln!("Failed to initialize tracing: {}", e);
        std::process::exit(1);
    }

    // 创建命令执行器
    let executor = CommandExecutor::new(cli.clone());

    // 执行命令
    match executor.execute().await {
        Ok(()) => return Ok(()),
        Err(e) => {
            if let Some(label) = seed_label {
                eprintln!("{label} failed: {e}");
                std::process::exit(1);
            }
            // 如果是服务器启动标记，继续启动服务器
            if e.to_string() != "SERVER_START" {
                log::error!("Command execution failed: {}", e);
                std::process::exit(1);
            }
        }
    }

    // ====================================================================
    // 以下是原有的服务器启动逻辑
    // ====================================================================

    // An explicit non-development environment or CLI mode forbids the local provider.
    // The command executor can set RUN_MODE, so retain the value used to load config.
    let kms_run_mode = match configured_run_mode.as_deref() {
        Some(mode) if mode != "development" => mode.to_str().unwrap_or_default(),
        _ => &cli.env,
    };
    let _kms_envelope = match app_config.kms.open(kms_run_mode) {
        Ok(provider) => provider,
        Err(error) => {
            eprintln!("startup failed: {error}");
            std::process::exit(2);
        }
    };

    let adapters = match config::adapters::validate(&app_config, &role_set) {
        Ok(backend) => backend,
        Err(error) => {
            eprintln!("startup failed: {error}");
            std::process::exit(2);
        }
    };
    let platform_bus = match mq::PlatformBus::from_env(adapters.mq) {
        Ok(bus) => Arc::new(bus),
        Err(error) => {
            eprintln!("startup failed: {error}");
            std::process::exit(2);
        }
    };
    #[cfg(feature = "redis-cache")]
    let redis_probe = match startup::redis_readiness_probe(&app_config.adapters.cache.backend) {
        Ok(probe) => probe,
        Err(error) => {
            eprintln!("startup failed: {error}");
            std::process::exit(2);
        }
    };
    #[cfg(not(feature = "redis-cache"))]
    let redis_probe = health::disabled_probe("redis");
    let analytics_runtime = Arc::new(
        analytics::AnalyticsRuntime::new(adapters.analytics, &app_config.analytics)
            .map_err(|error| std::io::Error::new(ErrorKind::InvalidInput, error))?,
    );
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    let search_client = if let Some(backend) = adapters.search {
        match app_config.search.client(backend).await {
            Ok(client) => Some(Arc::new(client)),
            Err(error) => {
                eprintln!("startup failed: {error}");
                std::process::exit(2);
            }
        }
    } else {
        None
    };
    #[cfg(all(
        feature = "diesel-backend",
        any(feature = "search-typesense", feature = "search-meilisearch")
    ))]
    let search_run_mode = env::var("RUN_MODE").unwrap_or_else(|_| "development".into());

    // 从命令行参数获取服务器配置
    let (host, port) = match &cli.command {
        Some(Commands::Serve { host, port, .. }) => (host.clone(), *port),
        _ => {
            let host = env::var("SERVER_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
            let port: u16 = env::var("SERVER_PORT")
                .unwrap_or_else(|_| "8080".to_string())
                .parse()
                .unwrap_or(8080);
            (host, port)
        }
    };

    log::info!(
        "Starting server at {}:{} (MP_ROLE={}, surfaces={:?}, workers={:?})",
        host,
        port,
        role_set,
        role_set.surfaces(),
        role_set.workers()
    );

    // 初始化国际化服务
    let i18n = errors::load_i18n("locales").expect("Failed to load i18n locales");
    i18n::set_global(i18n.clone());
    log::info!("Loaded i18n locales");

    // 创建数据库管理器（供 Casbin、FileService、RepositoryManager 复用）
    let mut db_manager = crate::repository::DatabaseManager::from_env()
        .await
        .expect("Failed to create database manager");
    let system_metrics = Arc::new(monitoring::SystemMetrics::default());
    db_manager.set_system_metrics(system_metrics.clone());

    // mp-server.md §3 step 6: pending migrations -> exit code 3 before any port is bound (no skip switch).
    #[cfg(feature = "diesel-backend")]
    {
        let database_url = env::var("DATABASE_URL").unwrap_or_default();
        if let Err(f) = migration_gate::assert_no_pending(&database_url) {
            log::error!("startup migration assertion failed: {}", f.message);
            eprintln!("startup migration assertion failed: {}", f.message);
            std::process::exit(f.exit_code);
        }
        log::info!("startup migration assertion passed: no pending migrations");
        // tenant-isolation spec: never serve as a table owner or superuser (they bypass RLS).
        if let Err(f) = migration_gate::assert_serving_role(&database_url) {
            log::error!("startup role assertion failed: {}", f.message);
            eprintln!("startup role assertion failed: {}", f.message);
            std::process::exit(f.exit_code);
        }
        log::info!("startup role assertion passed: connection role does not own tables");
    }

    #[cfg(feature = "diesel-backend")]
    let db_pool = db_manager.diesel_pool().cloned();

    let mut im_host = im_bootstrap::ImHost::new(
        role_set.runs_im(),
        #[cfg(feature = "diesel-backend")]
        db_pool.as_ref(),
    )?;
    // PostgreSQL remains the authority for audit and platform IM when repositories use ScyllaDB.
    #[cfg(feature = "diesel-backend")]
    let postgres_pool = db_pool.as_ref().or(im_host.platform_pool()).cloned();

    // 初始化审计日志管理器
    #[cfg(feature = "diesel-backend")]
    let audit_init = audit::AuditLogManager::new(postgres_pool.clone()).await;

    #[cfg(not(feature = "diesel-backend"))]
    let audit_init = audit::AuditLogManager::new().await;

    let audit_manager = match startup::required_dependency("audit", audit_init) {
        Ok(manager) => {
            log::info!("Audit log manager initialized");
            Some(Arc::new(manager))
        }
        Err(error) => return Err(error),
    };

    // The compatibility tracker is the disabled-mode consumer of legacy user events.
    let analytics_manager = if analytics_runtime.enabled() {
        None
    } else {
        match analytics::AnalyticsManager::new().await {
            Ok(manager) => Some(Arc::new(manager)),
            Err(_) => {
                log::warn!("Legacy analytics tracker initialization failed");
                None
            }
        }
    };

    // 初始化分析查询服务
    let analytics_query_service = match analytics::AnalyticsQueryService::new().await {
        Ok(service) => {
            log::info!("Analytics query service initialized");
            Some(Arc::new(service))
        }
        Err(e) => {
            log::warn!(
                "Failed to initialize analytics query service: {}. Analytics queries disabled.",
                e
            );
            None
        }
    };

    // 初始化租户服务（统一通过 Repository 选路，避免运行时写死 Diesel）
    let tenant_service = services::TenantService::new(db_manager.tenant_repository());

    // 初始化菜单服务（统一通过 Repository 选路，避免运行时写死 Diesel）
    let menu_service = Arc::new(services::MenuService::new(db_manager.menu_repository()));

    // 初始化认证服务（统一通过 Repository 选路，避免运行时写死 Diesel）
    let auth_service = {
        let mut service = services::AuthService::new()
            .with_user_repository(db_manager.user_repository())
            .with_refresh_session_repository(db_manager.auth_refresh_session_repository())
            .with_auth_session_outbox_repository(db_manager.auth_session_outbox_repository());
        service = im_bootstrap::ImHost::prepare_auth(service, &db_manager);
        #[cfg(feature = "diesel-backend")]
        if let Some(pool) = db_pool.clone() {
            service = service.with_session_pool(pool);
        }
        if let Some(audit) = &audit_manager {
            service = service.with_audit(audit.clone());
        }
        if let Some(analytics) = &analytics_manager {
            service = service.with_analytics(analytics.clone());
        }
        Arc::new(service)
    };

    let user_id_allocator = im_bootstrap::ImHost::user_id_allocator(&db_manager).await;

    // 初始化用户服务（统一通过 Repository 选路，避免运行时写死 Diesel）
    let user_service = Arc::new(services::UserService::new(
        auth_service.as_ref().clone(),
        db_manager.user_repository(),
        audit_manager.clone(),
        user_id_allocator,
    ));

    // Initialize Casbin Enforcer with Database Adapter
    let casbin_model =
        env::var("CASBIN_MODEL_PATH").unwrap_or_else(|_| "casbin/model.conf".to_string());
    if let Ok(policy_path) = env::var("CASBIN_POLICY_PATH") {
        log::warn!(
            "CASBIN_POLICY_PATH={} is ignored. Casbin policies are loaded from database only.",
            policy_path
        );
    }

    let model = DefaultModel::from_file(&casbin_model)
        .await
        .expect("Failed to load Casbin model");

    use repository::DelegatingCasbinRepository;
    use services::casbin::CasbinService;
    use services::casbin_adapter::DatabaseAdapter;

    let casbin_repo = Arc::new(DelegatingCasbinRepository::new(
        db_manager.casbin_repository(),
    ));
    let adapter = DatabaseAdapter::new(casbin_repo.clone());

    let enforcer = Enforcer::new(model.clone(), adapter)
        .await
        .expect("Failed to initialize Casbin enforcer with database adapter");
    let enforcer = Arc::new(RwLock::new(enforcer));

    let policy_backend = db_manager.backend();
    let casbin_svc =
        CasbinService::new(enforcer.clone(), casbin_repo.clone()).with_backend(policy_backend);
    let tenant_service = if policy_backend == repository::DatabaseBackend::Diesel {
        #[cfg(feature = "diesel-backend")]
        {
            let pg_pool = db_manager
                .diesel_pool()
                .cloned()
                .ok_or_else(|| std::io::Error::other("PostgreSQL policy pool is unavailable"))?;
            let tenants = repository::diesel_impl::DieselCasbinRepository::catalog_tenants(pg_pool)
                .await
                .map_err(std::io::Error::other)?;
            casbin_svc.init_platform_policies().await.map_err(|error| {
                std::io::Error::other(format!("initialize platform policies: {error:?}"))
            })?;
            casbin_svc
                .init_catalog_for_tenants(&tenants)
                .await
                .map_err(|error| {
                    std::io::Error::other(format!("initialize tenant policies: {error:?}"))
                })?;
            Arc::new(tenant_service.with_policy_catalog(enforcer.clone()))
        }
        #[cfg(not(feature = "diesel-backend"))]
        return Err(std::io::Error::other(
            "PostgreSQL policy backend is unavailable",
        ));
    } else {
        if let Err(e) = casbin_svc.init_default_policies("default").await {
            log::warn!("Failed to initialize default policies: {:?}", e);
        }
        match casbin_svc.list_domains().await {
            Ok(domains) => {
                for domain in domains.iter().filter(|domain| domain.as_str() != "default") {
                    if let Err(e) = casbin_svc.init_default_policies(domain).await {
                        log::warn!(
                            "Failed to ensure baseline policies for domain {}: {:?}",
                            domain,
                            e
                        );
                    }
                }
            }
            Err(e) => log::warn!(
                "Failed to list domains when ensuring baseline policies: {:?}",
                e
            ),
        }
        Arc::new(tenant_service)
    };
    let casbin_service = Arc::new(RwLock::new(casbin_svc));

    log::info!("Casbin enforcer initialized with database adapter");

    log::info!("Application configuration loaded {:?}", &app_config);

    let monitoring_enabled = env::var("MONITORING_ENABLED")
        .ok()
        .and_then(|value| value.parse::<bool>().ok())
        .unwrap_or(app_config.monitoring.enabled);
    let metrics_path = env::var("MONITORING_METRICS_PATH")
        .unwrap_or_else(|_| app_config.monitoring.metrics_path.clone());

    // 初始化文件服务（按 DatabaseManager 激活后端统一选路）
    let (file_service, file_storage) = {
        use services::FileService;

        let mut file_config = app_config.filesystem.clone();
        file_config
            .local
            .buckets
            .retain(|bucket| bucket.name != storage::PLATFORM_EXPORTS_BUCKET);
        file_config
            .s3
            .buckets
            .retain(|bucket| bucket.name != storage::PLATFORM_EXPORTS_BUCKET);
        let file_storage = storage::FileStorage::new(&file_config, &app_config.storage_transfer)
            .map_err(|error| std::io::Error::new(ErrorKind::InvalidInput, error))?;

        // 创建文件仓储
        let file_repository = db_manager.file_repository();

        // 创建文件服务
        let file_svc = FileService::new(
            file_storage.backend(),
            file_config,
            file_repository,
            audit_manager.as_ref().map(|am| am.clone()),
        );

        startup::required_dependency("storage", file_svc.init().await)?;

        log::info!("File service initialized");
        (Arc::new(RwLock::new(file_svc)), file_storage)
    };

    im_host
        .start(im_bootstrap::ImLaunch {
            database: db_manager,
            bind: (&host, port),
            metrics: system_metrics.clone(),
            files: file_service.clone(),
            #[cfg(feature = "diesel-backend")]
            postgres: postgres_pool.as_ref(),
            #[cfg(feature = "diesel-backend")]
            kms: _kms_envelope.as_ref(),
            #[cfg(feature = "diesel-backend")]
            kms_config: &app_config.kms,
        })
        .await?;

    // Role-selected HTTP routes (mp-server.md §4). The upstream `api::configure` routes are console routes
    // (api role); the per-surface scopes (public / dist / oauth / open) arrive with f2 group 5. Health and
    // metrics are mounted for every role.
    let business_routes_enabled = role_set.surfaces().contains(&roles::Surface::Console);
    // 后台 worker（mp-server.md §8，f2 第 10 组）：按 MP_ROLE 选出可运行的 worker，各自抢 PG 租约后运行。
    // TTL 清理 worker 在此注册；其它 worker 由其属主 change 完成后追加到清单。
    let worker_shutdown = tokio_util::sync::CancellationToken::new();
    #[cfg(feature = "diesel-backend")]
    let worker_handles = {
        let analytics_outbox = app_config.analytics.outbox;
        let revocation =
            oauth_revocation::OAuthRevocationWorker::new(Arc::new(worker::SystemClock));
        #[cfg(feature = "redis-cache")]
        let revocation = if role_set.workers().contains("oauth_revocation")
            && app_config
                .adapters
                .cache
                .backend
                .eq_ignore_ascii_case("redis")
        {
            let invalid = || {
                std::io::Error::new(
                    ErrorKind::InvalidInput,
                    "invalid revocation notification configuration",
                )
            };
            let database_url = env::var("DATABASE_URL").map_err(|_| invalid())?;
            let keys = config::redis_cache_keyspace().map_err(|_| invalid())?;
            let topology =
                mp_infra::redis_runtime::RedisConfig::from_platform_env().map_err(|_| invalid())?;
            let cache = mp_infra::cache::CacheClient::from_topology(topology, keys)
                .map_err(|_| invalid())?;
            revocation.with_notifications(database_url, cache)
        } else {
            revocation
        };
        let mut available: Vec<Arc<dyn worker::Worker>> = vec![
            Arc::new(ttl_cleaner::IdempotencyKeyCleaner),
            Arc::new(
                ttl_cleaner::ApprovalExpiryCleaner::new(Arc::new(worker::SystemClock))
                    .with_audit(audit_manager.clone()),
            ),
            Arc::new(ttl_cleaner::NativeOtpCleaner::new(Arc::new(
                worker::SystemClock,
            ))),
            Arc::new(ttl_cleaner::DistributionCredentialCleaner::new(Arc::new(
                worker::SystemClock,
            ))),
            Arc::new(revocation),
            Arc::new(upload_session_reaper::UploadSessionReaper::new(
                storage::create_storage_backend(&app_config.filesystem),
            )),
            Arc::new(
                analytics::flusher::AnalyticsFlusher::configured(analytics_runtime.clone())
                    .with_outbox_policy(analytics_outbox),
            ),
            Arc::new(
                partition_maintainer::PartitionMaintainer::new(Arc::new(
                    audit_archive::ParquetAuditArchiver::from_config(&app_config.filesystem),
                ))
                .with_analytics_outbox_policy(analytics_outbox),
            ),
        ];
        #[cfg(feature = "miniapp-sdk-oauth")]
        if role_set.workers().contains("native_otp_sender") {
            let delivery = &app_config.native_otp_delivery;
            let invalid = |message| std::io::Error::new(ErrorKind::InvalidInput, message);
            match (&delivery.email_url, &delivery.sms_url, &delivery.bearer) {
                (None, None, None) => {}
                (Some(email), Some(sms), Some(bearer)) => {
                    let transport = outbox::native_otp::NativeOtpTransport::new(
                        email,
                        sms,
                        bearer.expose(),
                        kms_run_mode == "development",
                    )
                    .map_err(invalid)?;
                    let (Some(pool), Some(kms), Some(reference)) = (
                        db_pool.clone(),
                        _kms_envelope.clone(),
                        app_config.kms.tenant_key_wrap_ref.as_deref(),
                    ) else {
                        return Err(invalid(
                            "native OTP delivery requires PostgreSQL and a tenant key KMS",
                        ));
                    };
                    let keys = Arc::new(services::tenant_key::TenantKeyService::new(
                        pool, kms, reference,
                    ));
                    available.push(Arc::new(outbox::native_otp::NativeOtpSender::new(
                        keys,
                        Arc::new(worker::SystemClock),
                        transport,
                    )));
                }
                _ => {
                    return Err(invalid(
                        "native OTP delivery requires both endpoints and a credential",
                    ))
                }
            }
        }
        im_bootstrap::ImHost::extend_workers(&mut available);
        if let Some(mirror) =
            audit::AuditMirrorWorker::from_config(&app_config.audit).map_err(|_| {
                std::io::Error::new(
                    ErrorKind::InvalidInput,
                    "invalid audit mirror configuration",
                )
            })?
        {
            available.push(Arc::new(mirror));
        }
        if let Some(audit) = audit_manager
            .as_ref()
            .filter(|_| role_set.workers().contains(host_key_expirer::LEASE_NAME))
        {
            let expirer =
                host_key_expirer::HostKeyExpirer::new(Arc::new(worker::SystemClock), audit.clone());
            #[cfg(feature = "redis-cache")]
            let expirer = if app_config
                .adapters
                .cache
                .backend
                .eq_ignore_ascii_case("redis")
            {
                let invalid_cache = || {
                    std::io::Error::new(
                        ErrorKind::InvalidInput,
                        "invalid host key expiry Redis configuration",
                    )
                };
                let keys = config::redis_cache_keyspace().map_err(|_| invalid_cache())?;
                let topology = mp_infra::redis_runtime::RedisConfig::from_platform_env()
                    .map_err(|_| invalid_cache())?;
                let cache = mp_infra::cache::CacheClient::from_topology(topology, keys)
                    .map_err(|_| invalid_cache())?;
                expirer.with_redis(cache, system_metrics.clone())
            } else {
                expirer
            };
            available.push(Arc::new(expirer));
        }
        #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
        let available = {
            let mut available = available;
            if let Some(engine) = search_client
                .as_ref()
                .filter(|_| role_set.workers().contains("search_indexer"))
            {
                use mp_infra::cache::CacheClient;

                let redis_url =
                    env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".into());
                let keys = config::redis_cache_keyspace()
                    .map_err(|error| std::io::Error::new(ErrorKind::InvalidInput, error))?;
                #[cfg(feature = "redis-cache")]
                let redis = if app_config
                    .adapters
                    .cache
                    .backend
                    .eq_ignore_ascii_case("redis")
                {
                    let config = mp_infra::redis_runtime::RedisConfig::from_platform_env()
                        .map_err(|_| {
                            std::io::Error::new(
                                ErrorKind::InvalidInput,
                                "invalid Redis cache topology for search indexer",
                            )
                        })?;
                    CacheClient::from_topology(config, keys)
                } else {
                    CacheClient::open(&redis_url, keys)
                };
                #[cfg(not(feature = "redis-cache"))]
                let redis = CacheClient::open(&redis_url, keys);
                let redis = redis.map_err(|_| {
                    std::io::Error::new(
                        ErrorKind::InvalidInput,
                        "invalid REDIS_URL for search indexer",
                    )
                })?;
                let prefix = app_config.search.projection_prefix(&search_run_mode)?;
                available.push(Arc::new(
                    search::indexer::SearchIndexer::new(
                        engine.clone(),
                        redis.clone(),
                        prefix.clone(),
                        app_config.i18n.supported_locales.clone(),
                    )
                    .with_config(&app_config.search),
                ));
                available.push(Arc::new(
                    search::rebuild::SearchRebuilder::new(
                        engine.clone(),
                        redis,
                        prefix,
                        app_config.i18n.supported_locales.clone(),
                    )
                    .with_config(&app_config.search),
                ));
            }
            available
        };
        match db_pool.clone() {
            Some(pool) => {
                worker::start_for_roles(&role_set, &available, pool, worker_shutdown.clone())
            }
            None => Vec::new(),
        }
    };

    // CORS 只作用于控制台、公开面与 /api/v1 旧路由（api-conventions §9）
    let cors_config = middleware::CorsConfig::from_env();
    log::info!("CORS allowed origins: {:?}", cors_config.allowed_origins);

    // 克隆数据用于闭包
    let audit_manager_data = audit_manager.clone();
    let analytics_manager_data = analytics_manager.clone();
    let analytics_query_data = analytics_query_service.clone();
    let auth_service_data = auth_service.clone();
    let tenant_service_data = tenant_service.clone();
    let menu_service_data = menu_service.clone();
    let user_service_data = user_service.clone();
    let system_metrics_data = system_metrics.clone();
    let monitoring_enabled_data = monitoring_enabled;
    let metrics_path_data = metrics_path.clone();

    // AppState（mp-server.md §6）；旧 handler 仍按单个 web::Data 取服务，P1 拆 crate 时删除
    let cursor_codec =
        pagination::CursorCodec::from_server_secret(app_config.jwt.secret.expose().as_bytes());
    let app_state = Arc::new(surfaces::AppState {
        cfg: Arc::new(app_config.clone()),
        i18n: Arc::new(i18n.clone()),
        metrics: system_metrics.clone(),
        #[cfg(feature = "diesel-backend")]
        pool: db_pool.clone(),
        audit: audit_manager.clone(),
        files: file_service.clone(),
        enforcer: enforcer.clone(),
        cursor: cursor_codec.clone(),
    });
    let served_surfaces = role_set.surfaces();
    let min_sdk_version = version::min_sdk_version_from_env();
    // db / migrations / audit / storage and an enabled IM runtime block readiness.
    let health_probes = {
        let mut probes: Vec<Arc<dyn health::ReadinessProbe>> = Vec::new();
        #[cfg(feature = "diesel-backend")]
        {
            match postgres_pool.clone() {
                Some(pool) => probes.push(health::db_probe(pool)),
                None => probes.push(health::disabled_probe("db")),
            }
            probes.push(health::migrations_probe(
                env::var("DATABASE_URL").unwrap_or_default(),
                std::time::Duration::from_secs(60),
            ));
        }
        probes.push(health::audit_probe(audit_manager.clone()));
        probes.push(health::storage_probe(file_service.clone()));
        probes.push(redis_probe);
        probes.push(startup::mq_readiness_probe(platform_bus.clone()));
        #[cfg(not(any(feature = "search-typesense", feature = "search-meilisearch")))]
        probes.push(health::disabled_probe("search"));
        #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
        probes.push(startup::search_readiness_probe(search_client.clone()));
        probes.push(analytics_runtime.readiness_probe());
        probes.push(im_host.readiness_probe());
        health::HealthProbes(probes)
    };
    log::info!(
        "MIN_SDK_VERSION {min_sdk_version}, contract {}",
        version::CONTRACT_RELEASE_ID
    );
    // 租户目录：public.tenants，30 秒进程内缓存（f2 任务 7.1）；无 Diesel 连接池时一律 1003
    let tenant_directory = {
        #[cfg(feature = "diesel-backend")]
        let inner: Arc<dyn surfaces::console::TenantDirectory> = match db_pool.clone() {
            Some(pool) => Arc::new(surfaces::tenancy::PgTenantDirectory::new(pool)),
            None => Arc::new(surfaces::console::NoTenantDirectory),
        };
        #[cfg(not(feature = "diesel-backend"))]
        let inner: Arc<dyn surfaces::console::TenantDirectory> =
            Arc::new(surfaces::console::NoTenantDirectory);
        Arc::new(surfaces::tenancy::CachedTenantDirectory::new(
            inner,
            surfaces::tenancy::TENANT_CACHE_TTL,
        ))
    };
    // 幂等存储（f2 任务 9.2）：没有数据库时所有写请求照常执行、不重放
    #[cfg(feature = "diesel-backend")]
    let idempotency_deps = db_pool.clone().map(|pool| {
        Arc::new(crate::idempotency::IdempotencyDeps::new(
            Arc::new(crate::idempotency::store::PgIdempotencyStore::new(pool)),
            app_config.jwt.secret.expose().as_bytes(),
        ))
    });
    #[cfg(not(feature = "diesel-backend"))]
    let idempotency_deps = None;
    #[cfg(feature = "diesel-backend")]
    let serves_dist = served_surfaces.contains(&roles::Surface::Dist);
    #[cfg(feature = "diesel-backend")]
    let serves_oauth = served_surfaces.contains(&roles::Surface::OAuth);
    #[cfg(feature = "miniapp-sdk-oauth")]
    let serves_open = served_surfaces.contains(&roles::Surface::Open);
    #[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
    let surface_cache = if (business_routes_enabled
        || serves_dist
        || serves_oauth
        || served_surfaces.contains(&roles::Surface::Public))
        && db_pool.is_some()
        && app_config
            .adapters
            .cache
            .backend
            .eq_ignore_ascii_case("redis")
    {
        let invalid_cache =
            || std::io::Error::new(ErrorKind::InvalidInput, "invalid API Redis configuration");
        let keys = config::redis_cache_keyspace()
            .map_err(|error| std::io::Error::new(ErrorKind::InvalidInput, error))?;
        let topology = mp_infra::redis_runtime::RedisConfig::from_platform_env()
            .map_err(|_| invalid_cache())?;
        Some(
            mp_infra::cache::CacheClient::from_topology(topology, keys)
                .map_err(|_| invalid_cache())?,
        )
    } else {
        None
    };
    #[cfg(feature = "diesel-backend")]
    let tenant_branding_runtime = db_pool
        .clone()
        .filter(|_| served_surfaces.contains(&roles::Surface::Public))
        .map(|pool| {
            let runtime =
                surfaces::tenant_branding::TenantBrandingRuntime::new(pool, file_storage.backend());
            #[cfg(feature = "redis-cache")]
            let runtime = runtime.with_cache(surface_cache.clone());
            web::Data::new(runtime)
        });
    #[cfg(feature = "diesel-backend")]
    let public_website_runtime = db_pool
        .clone()
        .filter(|_| served_surfaces.contains(&roles::Surface::Public))
        .map(|pool| {
            let runtime = surfaces::public_website::PublicWebsiteRuntime::new(pool);
            #[cfg(feature = "redis-cache")]
            let runtime = runtime.with_cache(surface_cache.clone());
            web::Data::new(runtime)
        });
    #[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
    let worker_handles = {
        let mut handles = worker_handles;
        if let Some(pool) = db_pool.clone().filter(|_| business_routes_enabled) {
            let sync = services::casbin_reload::CasbinReload::new(
                pool,
                model,
                enforcer.clone(),
                casbin_repo,
                surface_cache.clone(),
            );
            handles.push(tokio::spawn(sync.run(worker_shutdown.clone())));
        }
        handles
    };
    #[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
    let console_runtime = if business_routes_enabled {
        console_runtime::ConsoleRuntime::from_config(
            &app_config,
            db_pool.clone(),
            surface_cache.clone(),
            _kms_envelope.clone(),
            kms_run_mode,
        )?
    } else {
        None
    };
    #[cfg(not(all(feature = "diesel-backend", feature = "redis-cache")))]
    if business_routes_enabled
        && app_config
            .jwt
            .console
            .signing_keys()
            .map_err(|_| {
                std::io::Error::new(ErrorKind::InvalidInput, "invalid console signing keys")
            })?
            .is_some()
    {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            "console authentication requires the diesel-backend and redis-cache features",
        ));
    }
    let console_verifier: Arc<dyn surfaces::console::ConsoleTokenVerifier> =
        Arc::new(surfaces::console::RejectAllTokens);
    #[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
    let console_verifier = console_runtime
        .as_ref()
        .map_or(console_verifier, |runtime| runtime.verifier.clone());
    let surface_chains = surfaces::SurfaceChains {
        console: surfaces::ConsoleDeps {
            verifier: console_verifier,
            tenants: tenant_directory.clone(),
            permissions: Arc::new(enforcer.clone()),
        },
        features: surfaces::disabled::FeatureSwitches::from_config(&app_config),
        idempotency: idempotency_deps,
    };
    #[cfg(feature = "miniapp-distribution")]
    let (console_search, dist_search) =
        if let Some(pool) = db_pool.clone().filter(|_| business_routes_enabled) {
            let query = search::query::MiniAppSearch::disabled();
            #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
            let query = if let Some(client) = &search_client {
                search::query::MiniAppSearch::with_engine(
                    app_config.search.projection_prefix(&search_run_mode)?,
                    client.clone(),
                )
            } else {
                query
            };
            let query = Arc::new(query);
            let console = surfaces::search::ConsoleSearchRuntime::new(pool.clone(), query.clone());
            let distribution = serves_dist.then(|| {
                surfaces::search::DistSearchRuntime::new(
                    pool,
                    query,
                    file_storage.backend(),
                    app_config.i18n.supported_locales.clone(),
                )
            });
            (Some(console), distribution)
        } else {
            (None, None)
        };
    #[cfg(feature = "diesel-backend")]
    let host_signature_verifier = if serves_dist || serves_oauth {
        match (
            db_pool.clone(),
            _kms_envelope.clone(),
            app_config.kms.host_key_wrap_ref.as_deref(),
        ) {
            (Some(pool), Some(kms), Some(host_key_ref)) => {
                let host_verifier = surfaces::host_signature::HostSignatureMiddleware::new(
                    pool,
                    kms,
                    host_key_ref,
                    Arc::new(worker::SystemClock),
                    app_config.dist.host_sign_window_secs,
                );
                #[cfg(feature = "redis-cache")]
                let host_verifier = if let Some(cache) = surface_cache.clone() {
                    host_verifier
                        .with_redis(cache, system_metrics.clone())
                        .with_replay_ttl_secs(app_config.dist.host_sig_replay_ttl_secs)
                        .map_err(|error| std::io::Error::new(ErrorKind::InvalidInput, error))?
                } else {
                    host_verifier
                };
                Some(web::Data::new(host_verifier))
            }
            _ => None,
        }
    } else {
        None
    };
    #[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
    let credential_caches = surface_cache.clone().map(|cache| {
        web::Data::new(services::CredentialCacheInvalidator::new(
            cache,
            system_metrics.clone(),
        ))
    });
    #[cfg(feature = "diesel-backend")]
    let registration_runtime = if serves_dist && host_signature_verifier.is_some() {
        match (
            db_pool.clone(),
            _kms_envelope.clone(),
            app_config.kms.tenant_key_wrap_ref.as_deref(),
        ) {
            (Some(pool), Some(kms), Some(tenant_key_ref)) => {
                let tenant_keys =
                    services::tenant_key::TenantKeyService::new(pool.clone(), kms, tenant_key_ref);
                let registration = surfaces::device_registration::DeviceRegistrationRuntime::new(
                    pool,
                    tenant_keys,
                    Arc::new(worker::SystemClock),
                )
                .with_manifest_token_ttl_days(app_config.dist.manifest_token_ttl_days);
                #[cfg(feature = "redis-cache")]
                let registration = if let Some(cache) = surface_cache.clone() {
                    registration.with_redis(cache, system_metrics.clone())
                } else {
                    registration
                };
                Some(web::Data::new(registration))
            }
            _ => None,
        }
    } else {
        None
    };
    #[cfg(feature = "miniapp-distribution")]
    let manifest_rotation_runtime = db_pool
        .clone()
        .filter(|_| serves_dist && host_signature_verifier.is_some())
        .map(|pool| {
            let runtime = surfaces::manifest_rotation::ManifestRotationRuntime::new(
                pool,
                Arc::new(worker::SystemClock),
            )
            .with_lifetimes(
                app_config.dist.manifest_token_ttl_days,
                app_config.dist.manifest_token_overlap_days,
            );
            #[cfg(feature = "redis-cache")]
            let runtime = if let Some(cache) = surface_cache.clone() {
                runtime.with_redis(cache, system_metrics.clone())
            } else {
                runtime
            };
            web::Data::new(runtime)
        });
    #[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
    let device_challenge_runtime = db_pool
        .clone()
        .filter(|_| serves_oauth)
        .zip(surface_cache.clone())
        .map(|(pool, cache)| {
            web::Data::new(surfaces::device_challenge::DeviceChallengeRuntime::new(
                pool,
                cache,
                app_config.oauth.platform_auth_base_domain.clone(),
                Arc::new(worker::SystemClock),
            ))
        });
    #[cfg(feature = "miniapp-sdk-oauth")]
    let oauth_tenant_keys = db_pool
        .clone()
        .filter(|_| serves_oauth || serves_open)
        .zip(_kms_envelope.clone())
        .zip(app_config.kms.tenant_key_wrap_ref.as_deref())
        .map(|((pool, kms), key_ref)| {
            web::Data::new(services::tenant_key::TenantKeyService::new(
                pool, kms, key_ref,
            ))
        });
    #[cfg(feature = "miniapp-sdk-oauth")]
    let open_file_runtime = if serves_open {
        let filesystem = &app_config.filesystem;
        let buckets = match filesystem.storage_mode {
            config::StorageModeConfig::Local => &filesystem.local.buckets,
            _ => &filesystem.s3.buckets,
        };
        let bucket = buckets.iter().find(|bucket| {
            bucket.policy == config::BucketPolicy::Private
                && bucket.name != storage::PLATFORM_EXPORTS_BUCKET
        });
        db_pool
            .clone()
            .zip(oauth_tenant_keys.clone())
            .zip(bucket)
            .map(|((pool, keys), bucket)| {
                web::Data::new(services::open_file_upload::OpenFileUploadService::new(
                    pool,
                    file_storage.backend(),
                    bucket.name.clone(),
                    filesystem.storage_mode.clone(),
                    keys.into_inner(),
                    Arc::new(worker::SystemClock),
                    app_config.oauth.platform_auth_base_domain.clone(),
                ))
            })
    } else {
        None
    };
    #[cfg(feature = "miniapp-sdk-oauth")]
    let serves_storage_transfer = business_routes_enabled || open_file_runtime.is_some();
    #[cfg(not(feature = "miniapp-sdk-oauth"))]
    let serves_storage_transfer = business_routes_enabled;
    #[cfg(feature = "miniapp-sdk-oauth")]
    let id_token_runtime = if serves_oauth {
        app_config
            .kms
            .open_oauth_identity_signer(kms_run_mode, app_config.oauth.signing_key_ref.as_deref())
            .map_err(|error| std::io::Error::new(ErrorKind::InvalidInput, error))?
            .map(web::Data::new)
    } else {
        None
    };
    #[cfg(feature = "miniapp-distribution")]
    let dist_snapshots = db_pool
        .clone()
        .filter(|_| serves_dist)
        .map(services::snapshot_reader::SnapshotReader::new);
    #[cfg(feature = "miniapp-distribution")]
    let snapshot_invalidator = dist_snapshots
        .clone()
        .or_else(|| {
            db_pool
                .clone()
                .filter(|_| business_routes_enabled)
                .map(services::snapshot_reader::SnapshotReader::new)
        })
        .map(|reader| {
            // Share the serving process's local entries and publish committed evictions to peers.
            #[cfg(feature = "redis-cache")]
            let reader = match surface_cache.clone() {
                Some(cache) => reader.with_redis(cache, system_metrics.clone()),
                None => reader,
            };
            web::Data::new(reader)
        });
    #[cfg(feature = "miniapp-distribution")]
    let release_runtime = snapshot_invalidator
        .as_ref()
        .filter(|_| business_routes_enabled)
        .map(|reader| {
            web::Data::new(surfaces::ReleaseRuntime::new(
                file_storage.backend(),
                reader.get_ref().clone(),
            ))
        });
    #[cfg(all(feature = "miniapp-distribution", feature = "redis-cache"))]
    let worker_handles = {
        let mut handles = worker_handles;
        if let Some(reader) = snapshot_invalidator.clone() {
            let shutdown = worker_shutdown.clone();
            handles.push(tokio::spawn(async move {
                reader.run_invalidations(shutdown).await
            }));
        }
        handles
    };
    #[cfg(all(feature = "miniapp-distribution", feature = "redis-cache"))]
    let dist_snapshots = if kms_run_mode == "development"
        && matches!(
            env::var("DIST_BENCHMARK_SHARED_SNAPSHOTS").as_deref(),
            Ok("1")
        ) {
        // The benchmark uses an immutable release fixture with explicit cache eviction.
        // General serving awaits commit-time invalidation for the remaining publication writers.
        snapshot_invalidator
            .as_ref()
            .map(|reader| reader.get_ref().clone())
    } else {
        dist_snapshots
    };
    #[cfg(feature = "miniapp-distribution")]
    let launch_runtime = db_pool
        .clone()
        .zip(dist_snapshots.clone())
        .map(|(pool, snapshots)| {
            let runtime = surfaces::launch::LaunchRuntime::new(
                pool,
                snapshots,
                Arc::new(worker::SystemClock),
                system_metrics.clone(),
            )
            .with_ticket_ttl_hours(app_config.dist.launch_ticket_ttl_hours);
            #[cfg(feature = "redis-cache")]
            let runtime = if let Some(cache) = surface_cache.clone() {
                runtime.with_redis(cache)
            } else {
                runtime
            };
            web::Data::new(runtime)
        });
    #[cfg(feature = "miniapp-distribution")]
    let manifest_runtime = if let (Some(pool), Some(snapshots)) = (db_pool.clone(), dist_snapshots)
    {
        let signer = surfaces::manifest::delivery_signer(
            &app_config.dist,
            file_storage.backend(),
            _kms_envelope.as_deref(),
        )
        .await?;
        let verifier = surfaces::manifest_token::ManifestTokenVerifier::new(
            pool,
            Arc::new(worker::SystemClock),
        );
        #[cfg(feature = "redis-cache")]
        let verifier = if let Some(cache) = surface_cache.clone() {
            verifier.with_redis(cache, system_metrics.clone())
        } else {
            verifier
        };
        let runtime = surfaces::manifest::ManifestRuntime::new(
            verifier,
            snapshots,
            signer,
            system_metrics.clone(),
        );
        #[cfg(feature = "redis-cache")]
        let runtime = if let Some(cache) = surface_cache.clone() {
            runtime.with_redis(cache)
        } else {
            runtime
        };
        Some(web::Data::new(runtime))
    } else {
        None
    };
    #[cfg(feature = "miniapp-distribution")]
    let dist_quota = (serves_dist && db_pool.is_some())
        .then(|| {
            middleware::rate_limit::dist_rate_limit::DistRateLimit::from_env(
                &app_config.dist,
                system_metrics.clone(),
            )
            .map(web::Data::new)
        })
        .transpose()?;
    #[cfg(feature = "diesel-backend")]
    let device_session_verifier = db_pool.clone().filter(|_| serves_oauth).map(|pool| {
        let verifier = surfaces::device_session::DeviceSessionVerifier::new(
            pool,
            Arc::new(worker::SystemClock),
        );
        #[cfg(feature = "redis-cache")]
        let verifier = match surface_cache.clone() {
            Some(cache) => verifier.with_redis(cache, system_metrics.clone()),
            None => verifier,
        };
        web::Data::new(verifier)
    });
    #[cfg(feature = "diesel-backend")]
    im_host
        .prepare_surfaces(
            &served_surfaces,
            db_pool.as_ref(),
            _kms_envelope.as_ref(),
            &app_config.kms,
            kms_run_mode,
        )
        .await?;
    #[cfg(feature = "diesel-backend")]
    let jwks_runtime = db_pool
        .clone()
        .filter(|_| {
            served_surfaces.contains(&roles::Surface::WellKnown)
                || ((serves_oauth || serves_open) && cfg!(feature = "miniapp-sdk-oauth"))
        })
        .map(|pool| {
            web::Data::new(surfaces::oauth_jwks::JwksRuntime::new(
                pool,
                Arc::new(worker::SystemClock),
                app_config.oauth.platform_auth_base_domain.clone(),
            ))
        });

    let shutdown_timeout = app_config.shutdown.timeout_secs.min(15);
    let shutdown_drain = std::time::Duration::from_secs(app_config.shutdown.drain_secs);
    let worker_max_blocking_threads = app_config.server.worker_max_blocking_threads;
    let shutdown_state = shutdown::ShutdownState::default();
    let http_shutdown_state = shutdown_state.clone();
    let im_http = im_host.clone();
    let server = HttpServer::new(move || {
        let mut app = App::new()
            .app_data(web::Data::from(app_state.clone()))
            .app_data(web::Data::from(tenant_directory.clone()))
            .app_data(web::Data::new(cursor_codec.clone()))
            .app_data(web::Data::new(i18n.clone()))
            .app_data(web::Data::new(enforcer.clone()))
            .app_data(web::Data::new(policy_backend))
            .app_data(web::Data::new(casbin_service.clone()))
            .app_data(web::Data::new(auth_service_data.clone()))
            .app_data(web::Data::new(app_config.clone()))
            .app_data(web::Data::new(file_service.clone()))
            .app_data(web::Data::new(tenant_service_data.clone()))
            .app_data(web::Data::new(menu_service_data.clone()))
            .app_data(web::Data::new(user_service_data.clone()));

        #[cfg(feature = "diesel-backend")]
        if let Some(branding) = &tenant_branding_runtime {
            app = app.app_data(branding.clone());
        }
        #[cfg(all(feature = "miniapp-distribution", feature = "redis-cache"))]
        if let Some(reader) = &snapshot_invalidator {
            app = app.app_data(reader.clone());
        }
        #[cfg(feature = "miniapp-distribution")]
        if let Some(runtime) = &release_runtime {
            app = app.app_data(runtime.clone());
        }
        #[cfg(feature = "diesel-backend")]
        if let Some(website) = &public_website_runtime {
            app = app.app_data(website.clone());
        }

        #[cfg(feature = "diesel-backend")]
        if let Some(verifier) = &host_signature_verifier {
            app = app.app_data(verifier.clone());
        }
        #[cfg(feature = "diesel-backend")]
        if let Some(registration) = &registration_runtime {
            app = app.app_data(registration.clone());
        }
        #[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
        if let Some(cache) = &credential_caches {
            app = app.app_data(cache.clone());
        }
        #[cfg(feature = "miniapp-distribution")]
        if let Some(rotation) = &manifest_rotation_runtime {
            app = app.app_data(rotation.clone());
        }
        #[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
        if let Some(challenge) = &device_challenge_runtime {
            app = app.app_data(challenge.clone());
        }
        #[cfg(feature = "miniapp-sdk-oauth")]
        if let Some(keys) = &oauth_tenant_keys {
            app = app.app_data(keys.clone());
        }
        #[cfg(feature = "miniapp-sdk-oauth")]
        if let Some(runtime) = &open_file_runtime {
            app = app.app_data(runtime.clone());
        }
        #[cfg(feature = "miniapp-sdk-oauth")]
        if let Some(signer) = &id_token_runtime {
            app = app.app_data(signer.clone());
        }
        #[cfg(feature = "diesel-backend")]
        if let Some(verifier) = &device_session_verifier {
            app = app.app_data(verifier.clone());
        }
        #[cfg(feature = "diesel-backend")]
        if let Some(runtime) = &jwks_runtime {
            app = app.app_data(runtime.clone());
        }
        #[cfg(feature = "miniapp-distribution")]
        if let Some(runtime) = &manifest_runtime {
            app = app.app_data(runtime.clone());
        }
        #[cfg(feature = "miniapp-distribution")]
        if let Some(runtime) = &launch_runtime {
            app = app.app_data(runtime.clone());
        }
        #[cfg(feature = "miniapp-distribution")]
        if let Some(quota) = &dist_quota {
            app = app.app_data(quota.clone());
        }

        // 健康面：live / ready 所有角色都挂；metrics 受 MONITORING_ENABLED 控制
        app = app
            .app_data(web::Data::new(health_probes.clone()))
            .app_data(web::Data::from(platform_bus.clone()))
            .app_data(web::Data::new(http_shutdown_state.clone()))
            .configure(health::configure);

        if monitoring_enabled_data {
            app = app
                .app_data(web::Data::from(system_metrics_data.clone()))
                .configure(|cfg| monitoring::configure_with_path(cfg, &metrics_path_data));
        }

        // 添加数据库连接池（仅在运行时实际使用 Diesel 后端时注入）
        #[cfg(feature = "diesel-backend")]
        {
            if let Some(pool) = db_pool.clone() {
                app = app.app_data(web::Data::new(pool));
            }
        }

        // 添加审计管理器（如果可用）
        if let Some(ref audit) = audit_manager_data {
            app = app.app_data(web::Data::new(audit.clone()));
        }

        // 添加分析管理器（如果可用）
        if let Some(ref analytics) = analytics_manager_data {
            app = app.app_data(web::Data::new(analytics.clone()));
        }

        // 添加分析查询服务（如果可用）
        if let Some(ref analytics_query) = analytics_query_data {
            app = app.app_data(web::Data::new(analytics_query.clone()));
        }

        app
            // actix 先执行最后一个 wrap。RequestId → HttpObservability → SecurityHeaders → Cors →
            // SDK 版本门 → IP 限流 → I18n → 上游 Auth → 上游 TenantIsolation（仅旧路由
            // 使用，f3 退役）；控制台 scope 内再接 ConsoleAuth → ConsoleTenant → TenantRateLimit → Casbin。
            .wrap(middleware::TenantIsolationMiddleware)
            .wrap(middleware::AuthMiddleware::new(auth_service_data.clone()))
            .wrap(middleware::i18n::I18nMiddleware)
            .wrap(middleware::HttpRateLimiter::from_env(
                middleware::HttpRateLimitConfig {
                    window: std::time::Duration::from_secs(
                        std::env::var("HTTP_RATE_LIMIT_WINDOW_SECS")
                            .ok()
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(60),
                    ),
                    max_requests: std::env::var("HTTP_RATE_LIMIT_MAX_REQUESTS")
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(120),
                },
            ))
            .wrap(version::SdkVersionGate::new(min_sdk_version))
            .wrap(middleware::SurfaceCors::new(cors_config.clone()))
            // Cache-Control 覆盖所有响应（含 CORS 预检）
            .wrap(middleware::SecurityHeaders)
            .wrap(middleware::HttpObservabilityMiddleware::new(
                system_metrics_data.clone(),
            ))
            .wrap(middleware::RequestIdMiddleware)
            .configure(|cfg| {
                #[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
                if let Some(runtime) = &console_runtime {
                    runtime.configure(cfg);
                }
                #[cfg(not(all(feature = "diesel-backend", feature = "redis-cache")))]
                let _ = cfg;
            })
            // API 路由（console 面，api / all 角色）
            .configure(|cfg| {
                if serves_storage_transfer {
                    // Register this exact route before the legacy /api/v1 scope.
                    file_storage.configure_transfer(cfg);
                }
                if business_routes_enabled {
                    api::configure(cfg);
                }
            })
            // 七个面的 scope（在上游路由之后注册，上游同前缀路由先匹配）；未挂载方法 → 404 / 1002
            .configure(|cfg| {
                surfaces::configure(
                    cfg,
                    &served_surfaces,
                    &surface_chains,
                    |surface, prefix, cfg| {
                        surfaces::mount_all(surface, prefix, cfg);
                        #[cfg(feature = "miniapp-distribution")]
                        if let Some(search) = &console_search {
                            search.mount(
                                cfg,
                                surface,
                                prefix,
                                surface_chains.console.permissions.clone(),
                            );
                        }
                        #[cfg(feature = "miniapp-distribution")]
                        if surface == mp_contract::Surface::Dist {
                            if let Some(search) = &dist_search {
                                surfaces::search::mount_dist(cfg, prefix, search.clone());
                            }
                        }
                    },
                )
            })
            .configure(|cfg| im_http.configure_http(cfg))
            // 健康面：GET /api/v1/version（所有角色）
            .configure(|cfg| version::configure(cfg, min_sdk_version))
            .default_service(web::to(surfaces::not_mounted))
    })
    .disable_signals()
    .shutdown_timeout(shutdown_timeout);

    let server = if let Some(limit) = worker_max_blocking_threads {
        log::info!("Maximum blocking threads per HTTP worker: {limit}");
        server.worker_max_blocking_threads(limit)
    } else {
        server
    };

    let tls_enabled = env::var("APP_TLS_ENABLED")
        .ok()
        .and_then(|v| v.parse::<bool>().ok())
        .unwrap_or(false);

    let server = if tls_enabled {
        let cert_path = env::var("TLS_CERT_PATH").map_err(|_| {
            std::io::Error::new(
                ErrorKind::InvalidInput,
                "APP_TLS_ENABLED=true but TLS_CERT_PATH is not set",
            )
        })?;
        let key_path = env::var("TLS_KEY_PATH").map_err(|_| {
            std::io::Error::new(
                ErrorKind::InvalidInput,
                "APP_TLS_ENABLED=true but TLS_KEY_PATH is not set",
            )
        })?;

        let tls_config = load_tls_config(&cert_path, &key_path)?;
        log::info!("TLS mode enabled on {}:{}", host, port);

        match server.bind_rustls_0_23((host.as_str(), port), tls_config) {
            Ok(server) => server,
            Err(err) => {
                if err.kind() == ErrorKind::AddrInUse {
                    return Err(build_addr_in_use_error(&host, port));
                }
                return Err(err);
            }
        }
    } else {
        match server.bind((host.as_str(), port)) {
            Ok(server) => server,
            Err(err) => {
                if err.kind() == ErrorKind::AddrInUse {
                    return Err(build_addr_in_use_error(&host, port));
                }
                return Err(err);
            }
        }
    };

    // G-05: Graceful shutdown with signal handling
    let http = server.run();
    let server_handle = http.handle();
    let server_task = tokio::spawn(http);

    // Wait for shutdown signals
    let shutdown_signal = async {
        let ctrl_c = tokio::signal::ctrl_c();
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            let mut sigterm =
                signal(SignalKind::terminate()).expect("Failed to install SIGTERM handler");
            tokio::select! {
                _ = ctrl_c => {
                    log::info!("Received SIGINT (Ctrl+C), initiating graceful shutdown...");
                }
                _ = sigterm.recv() => {
                    log::info!("Received SIGTERM, initiating graceful shutdown...");
                }
            }
        }
        #[cfg(not(unix))]
        {
            ctrl_c.await.expect("Failed to listen for Ctrl+C");
            log::info!("Received Ctrl+C, initiating graceful shutdown...");
        }
    };

    shutdown_signal.await;

    #[cfg(not(feature = "diesel-backend"))]
    let worker_handles = Vec::new();
    shutdown::graceful_shutdown(
        shutdown_state,
        shutdown_drain,
        worker_shutdown,
        worker_handles,
        im_host.stop(),
        server_handle,
    )
    .await;
    server_task.await.map_err(std::io::Error::other)??;

    im_host.drain_socket_cleanup().await;

    #[cfg(feature = "otel")]
    tracing_setup::shutdown_otel();
    log::info!("Server shutdown complete");
    Ok(())
}
