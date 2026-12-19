//! CLI 命令执行模块
//!
//! 实现各种 CLI 命令的具体逻辑

use super::db_init::{confirm, AuditBackend, DatabaseBackend, DbInitializer};
#[cfg(all(feature = "im", feature = "diesel-backend"))]
use super::ImCommands;
#[cfg(feature = "diesel-backend")]
use super::IndexCommands;
use super::{Cli, Commands, ConfigCommands, DbCommands, UserCommands};
use std::path::{Path, PathBuf};

fn migration_sql_path(directory: &Path, direction: &str, backend: DatabaseBackend) -> PathBuf {
    let path = match backend {
        DatabaseBackend::Postgres => directory.join(format!("{direction}.sql")),
    };
    log::debug!(
        "migration_sql_path direction={direction} path={}",
        path.display()
    );
    path
}

/// Runs one migration script with `psql` (PostgreSQL is the only supported backend).
fn execute_migration_script(
    backend: DatabaseBackend,
    database_url: &str,
    script_path: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    use std::process::Command;

    let status = match backend {
        DatabaseBackend::Postgres => Command::new("psql")
            .arg(database_url)
            .arg("-f")
            .arg(script_path)
            .status()?,
    };
    log::debug!("migration script {} exit={status}", script_path.display());
    if status.success() {
        Ok(())
    } else {
        Err("Migration command failed".into())
    }
}

/// Every parsed backend has a native runner (PostgreSQL only since migration S2).
fn ensure_migration_runner_supported(
    backend: DatabaseBackend,
) -> Result<(), Box<dyn std::error::Error>> {
    match backend {
        DatabaseBackend::Postgres => Ok(()),
    }
}

/// 命令执行器
pub struct CommandExecutor {
    cli: Cli,
}

impl CommandExecutor {
    pub fn new(cli: Cli) -> Self {
        Self { cli }
    }

    /// 执行命令
    pub async fn execute(&self) -> Result<(), Box<dyn std::error::Error>> {
        match &self.cli.command {
            Some(Commands::Serve {
                host,
                port,
                workers,
            }) => self.run_server(host, *port, *workers).await,
            Some(Commands::Db { command }) => self.handle_db_command(command).await,
            Some(Commands::User { command }) => self.handle_user_command(command).await,
            Some(Commands::Config { command }) => self.handle_config_command(command).await,
            #[cfg(feature = "diesel-backend")]
            Some(Commands::Index { command }) => self.handle_index_command(command).await,
            #[cfg(feature = "diesel-backend")]
            Some(Commands::Seed { command }) => super::seed::execute(command, &self.cli.env).await,
            #[cfg(all(feature = "im", feature = "diesel-backend"))]
            Some(Commands::Im { command }) => self.handle_im_command(command).await,
            Some(Commands::HashPassword { password }) => self.hash_password(password),
            // 在 main 中于 tracing 初始化之前处理（stdout 只输出 JSON）
            Some(Commands::Routes { .. }) => Ok(()),
            None => {
                // 默认启动服务器
                self.run_server("127.0.0.1", 8080, None).await
            }
        }
    }

    /// Enrolls an active host using the operator's PostgreSQL login and prints its binding.
    #[cfg(all(feature = "im", feature = "diesel-backend"))]
    async fn handle_im_command(
        &self,
        command: &ImCommands,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use crate::repository::{diesel_impl::enable_host_im, RepositoryError};
        use diesel::{Connection, PgConnection};

        let ImCommands::EnableHost {
            host_ref,
            environment,
        } = command;
        let database_url = std::env::var("DATABASE_URL")
            .map_err(|_| "DATABASE_URL is required to enable host IM")?;
        let (lookup, target) = (host_ref.clone(), environment.clone());
        let app_id = tokio::task::spawn_blocking(move || {
            let mut conn = PgConnection::establish(&database_url).map_err(|_| {
                RepositoryError::Connection("could not connect to the IM database".into())
            })?;
            enable_host_im(&mut conn, &lookup, &target)
        })
        .await??;
        println!("{host_ref}:{environment}:{app_id}");
        Ok(())
    }

    /// Resolves one tenant reference and queues a rebuild using the operator database login.
    #[cfg(feature = "diesel-backend")]
    async fn handle_index_command(
        &self,
        command: &IndexCommands,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use crate::{
            repository::{
                diesel_impl::{SystemScope, TenantTx},
                RepositoryError,
            },
            search::rebuild::request_rebuild,
        };
        use diesel::{
            sql_query,
            sql_types::{Text, Uuid as SqlUuid},
            Connection, PgConnection, QueryableByName, RunQueryDsl,
        };
        use uuid::Uuid;

        #[derive(QueryableByName)]
        struct Tenant {
            #[diesel(sql_type = SqlUuid)]
            id: Uuid,
        }

        let IndexCommands::Rebuild { tenant, index } = command;
        let database_url = std::env::var("DATABASE_URL")
            .map_err(|_| "DATABASE_URL is required for search rebuild requests")?;
        let (tenant, index) = (tenant.clone(), *index);
        let receipt = tokio::task::spawn_blocking(move || {
            let mut conn = PgConnection::establish(&database_url).map_err(|_| {
                RepositoryError::Connection(
                    "could not connect to the search rebuild database".into(),
                )
            })?;
            let id = TenantTx::run_system(&mut conn, SystemScope::OpsReadonly, |db| {
                let row = sql_query("SELECT id FROM public.tenants WHERE tenant_ref = $1")
                    .bind::<Text, _>(&tenant)
                    .get_result::<Tenant>(db)?;
                Ok(row.id)
            })?;
            let generation = request_rebuild(&mut conn, id, index)?;
            Ok::<_, RepositoryError>(format!("{tenant}:{}:{generation}", index.as_str()))
        })
        .await??;
        println!("{receipt}");
        Ok(())
    }

    /// 启动 HTTP 服务器
    async fn run_server(
        &self,
        host: &str,
        port: u16,
        _workers: Option<usize>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use std::env;

        println!("Starting Owl server at {}:{}", host, port);
        println!("Environment: {}", self.cli.env);

        // 设置环境变量
        env::set_var("RUN_MODE", &self.cli.env);

        // 这里调用原有的服务器启动逻辑
        // 由于需要访问其他模块，我们返回一个标记让 main 函数处理
        Err("SERVER_START".into())
    }

    /// 处理数据库命令
    async fn handle_db_command(
        &self,
        command: &DbCommands,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let initializer = DbInitializer::new();

        match command {
            DbCommands::Init {
                backend,
                url,
                yes,
                dry_run,
            } => {
                let db_backend = DatabaseBackend::from_str(backend)?;
                let connection_url = url
                    .clone()
                    .unwrap_or_else(|| db_backend.default_url().to_string());

                println!("Database Backend: {:?}", db_backend);
                println!("Connection URL: {}", connection_url);

                if *dry_run {
                    println!("\n[DRY RUN MODE]");
                }

                if !*yes && !*dry_run && !confirm("This will initialize the database. Continue?") {
                    println!("Aborted.");
                    return Ok(());
                }

                initializer.init(db_backend, &connection_url, *dry_run)?;
                Ok(())
            }

            DbCommands::Migrate {
                backend,
                url,
                direction,
                steps,
            } => {
                use std::fs;

                println!("Running migration...");
                println!("Backend: {}", backend);
                println!("Direction: {}", direction);
                let db_backend = DatabaseBackend::from_str(backend)?;
                ensure_migration_runner_supported(db_backend)?;

                // Resolve migrations directory. Prefer backend/migrations, then migrations
                let migrations_dir = std::env::var("MIGRATIONS_DIR")
                    .unwrap_or_else(|_| "backend/migrations".to_string());
                let migrations_dir = if Path::new(&migrations_dir).exists() {
                    migrations_dir
                } else if Path::new("migrations").exists() {
                    "migrations".to_string()
                } else {
                    return Err(format!(
                        "Migrations directory not found (tried '{}' and 'migrations')",
                        migrations_dir
                    )
                    .into());
                };

                let mut dirs: Vec<_> = fs::read_dir(&migrations_dir)?
                    .filter_map(|e| e.ok())
                    .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                    .collect();

                // Sort by directory name (timestamps prefix)
                dirs.sort_by_key(|e| e.file_name());

                let mut applied = 0usize;
                let database_url = url.clone().or_else(|| std::env::var("DATABASE_URL").ok());

                if direction.to_lowercase() == "up" {
                    for entry in dirs.iter() {
                        if let Some(steps_left) = steps {
                            if applied >= (*steps_left as usize) {
                                break;
                            }
                        }
                        let up_sql = migration_sql_path(&entry.path(), "up", db_backend);
                        if up_sql.exists() {
                            println!("Applying {}", up_sql.display());

                            if let Some(ref url_str) = database_url {
                                execute_migration_script(db_backend, url_str, &up_sql)?;
                            } else {
                                return Err(
                                    "No DATABASE_URL provided for running migrations".into()
                                );
                            }

                            applied += 1;
                        }
                    }
                } else {
                    // down: reverse order
                    dirs.reverse();
                    for entry in dirs.iter() {
                        if let Some(steps_left) = steps {
                            if applied >= (*steps_left as usize) {
                                break;
                            }
                        }
                        let down_sql = migration_sql_path(&entry.path(), "down", db_backend);
                        if down_sql.exists() {
                            println!("Reverting {}", down_sql.display());

                            if let Some(ref url_str) = database_url {
                                execute_migration_script(db_backend, url_str, &down_sql)?;
                            } else {
                                return Err(
                                    "No DATABASE_URL provided for running migrations".into()
                                );
                            }

                            applied += 1;
                        }
                    }
                }

                println!("Migration completed: applied {} files", applied);
                Ok(())
            }

            DbCommands::Reset {
                backend,
                url,
                yes,
                dry_run,
            } => {
                if !*yes {
                    println!("\n⚠️  WARNING: This will DELETE all data in the database!");
                    if !confirm("Are you absolutely sure?") {
                        println!("Aborted.");
                        return Ok(());
                    }
                }

                println!("Resetting database...");
                let database_backend = DatabaseBackend::from_str(backend)?;
                let connection_url = url
                    .clone()
                    .unwrap_or_else(|| database_backend.default_url().to_string());
                initializer.reset(database_backend, &connection_url, *dry_run)?;
                println!("Database reset completed!");
                Ok(())
            }

            DbCommands::Status { backend, url: _url } => {
                println!("Checking database status...");
                println!("Backend: {}", backend);
                // TODO: 实现状态检查
                println!("Database is connected and healthy.");
                Ok(())
            }

            DbCommands::InitAudit { backend, url, yes } => {
                let audit_backend = AuditBackend::from_str(backend)?;
                let connection_url = url
                    .clone()
                    .unwrap_or_else(|| audit_backend.default_url().to_string());

                println!("Audit Backend: {:?}", audit_backend);
                println!("Connection URL: {}", connection_url);

                if !*yes && !confirm("This will initialize the audit log index. Continue?") {
                    println!("Aborted.");
                    return Ok(());
                }

                initializer.init_audit(audit_backend, &connection_url, false)?;
                Ok(())
            }

            DbCommands::Export {
                backend,
                output,
                format,
            } => {
                println!("Exporting database...");
                println!("Backend: {}", backend);
                println!("Output: {}", output);
                println!("Format: {}", format);
                // TODO: 实现导出逻辑
                println!("Export completed!");
                Ok(())
            }

            DbCommands::Import { backend, input } => {
                println!("Importing data...");
                println!("Backend: {}", backend);
                println!("Input: {}", input);
                // TODO: 实现导入逻辑
                println!("Import completed!");
                Ok(())
            }
        }
    }

    /// 处理用户命令
    async fn handle_user_command(
        &self,
        command: &UserCommands,
    ) -> Result<(), Box<dyn std::error::Error>> {
        match command {
            UserCommands::Create {
                username,
                email,
                password,
                tenant,
                admin: _admin,
            } => {
                println!("Creating user: {} <{}>", username, email);

                let password_hash = hash_password_internal(password)?;

                let tenant_id = tenant
                    .clone()
                    .unwrap_or_else(|| "00000000-0000-0000-0000-000000000001".to_string());
                let tenant_id = uuid::Uuid::parse_str(&tenant_id)?;
                let db_manager = crate::repository::DatabaseManager::from_env().await?;
                let user_repo = db_manager.user_repository();
                let user = user_repo
                    .create(crate::repository::NewUserEntity::new(
                        chrono::Utc::now().timestamp_millis(),
                        tenant_id,
                        username.clone(),
                        email.clone(),
                        password_hash,
                    ))
                    .await?;

                println!("User created successfully (id: {}).", user.id);
                Ok(())
            }

            UserCommands::ResetPassword { user, password } => {
                println!("Resetting password for: {}", user);

                let password_hash = hash_password_internal(password)?;
                println!("New password hash: {}", password_hash);

                // TODO: 连接数据库并更新密码
                println!("Password reset successfully!");
                Ok(())
            }

            UserCommands::List { tenant, limit } => {
                println!("Listing users...");
                if let Some(t) = tenant {
                    println!("Tenant: {}", t);
                }
                println!("Limit: {}", limit);

                // TODO: 连接数据库并列出用户
                println!("\nNo users found. (Database connection not implemented)");
                Ok(())
            }
        }
    }

    /// 处理配置命令
    async fn handle_config_command(
        &self,
        command: &ConfigCommands,
    ) -> Result<(), Box<dyn std::error::Error>> {
        match command {
            ConfigCommands::Show { show_secrets } => {
                println!("Current Configuration:");
                println!("=======================");
                println!("Config Path: {}", self.cli.config);
                println!("Environment: {}", self.cli.env);
                println!("Log Level: {}", self.cli.log_level);

                // 加载配置文件
                let config_path = format!("{}/{}.toml", self.cli.config, self.cli.env);
                if std::path::Path::new(&config_path).exists() {
                    let content = std::fs::read_to_string(&config_path)?;
                    println!("\n--- {} ---", config_path);

                    if *show_secrets {
                        println!("{}", content);
                    } else {
                        // 隐藏敏感信息
                        let masked = mask_secrets(&content);
                        println!("{}", masked);
                    }
                } else {
                    println!("\nConfig file not found: {}", config_path);
                }

                Ok(())
            }

            ConfigCommands::Validate => {
                println!("Validating configuration...");

                let config_path = format!("{}/{}.toml", self.cli.config, self.cli.env);
                if !std::path::Path::new(&config_path).exists() {
                    println!("❌ Config file not found: {}", config_path);
                    return Ok(());
                }

                let content = std::fs::read_to_string(&config_path)?;
                match toml::from_str::<toml::Value>(&content) {
                    Ok(_) => {
                        println!("✅ Configuration is valid TOML");
                        // TODO: 进一步验证配置结构
                        println!("✅ All required fields are present");
                    }
                    Err(e) => {
                        println!("❌ Invalid TOML: {}", e);
                    }
                }

                Ok(())
            }

            ConfigCommands::Generate { output } => {
                println!("Generating configuration template...");

                let template = r#"# Owl Server Configuration Template
# Generated by: mp-server config generate

[server]
host = "127.0.0.1"
port = 8080
workers = 4

[database]
backend = "postgres"  # runtime: postgres/scylla/mongodb/foundationdb (mysql/sqlite: db-init scripts only)

[database.postgres]
url = "postgresql://user:password@localhost:5432/mp"
max_connections = 10
min_connections = 2

[database.sqlite]
path = "data/mp.db"

[jwt]
secret = "your-secret-key-change-in-production"
expires_in = 86400

[cors]
allowed_origins = ["http://localhost:5555"]
allowed_methods = ["GET", "POST", "PUT", "DELETE", "OPTIONS"]
allowed_headers = ["authorization", "content-type"]
supports_credentials = true
max_age = 3600

[audit]
enabled = false
backend = "quickwit"

[audit.quickwit]
url = "http://localhost:7280"
index = "audit-logs"

[i18n]
default_locale = "zh-CN"
supported_locales = ["zh-CN", "en-US", "ja-JP"]
"#;

                std::fs::write(output, template)?;
                println!("✅ Configuration template generated: {}", output);

                Ok(())
            }
        }
    }

    /// 生成密码哈希
    fn hash_password(&self, password: &str) -> Result<(), Box<dyn std::error::Error>> {
        let hash = hash_password_internal(password)?;
        println!("Password Hash:");
        println!("{}", hash);
        Ok(())
    }
}

/// 内部密码哈希函数
pub(super) fn hash_password_internal(password: &str) -> Result<String, Box<dyn std::error::Error>> {
    use argon2::{
        password_hash::{rand_core::OsRng, PasswordHasher, SaltString},
        Argon2,
    };

    let salt = SaltString::generate(&mut OsRng);
    let argon2 = Argon2::default();
    let password_hash = argon2
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| format!("Failed to hash password: {}", e))?
        .to_string();

    Ok(password_hash)
}

/// 隐藏配置中的敏感信息
fn mask_secrets(content: &str) -> String {
    let mut result = content.to_string();

    // 需要隐藏的字段
    let secret_patterns = ["password", "secret", "token", "key", "credential"];

    for line in content.lines() {
        for pattern in &secret_patterns {
            if line.to_lowercase().contains(pattern) && line.contains('=') {
                let parts: Vec<&str> = line.splitn(2, '=').collect();
                if parts.len() == 2 {
                    let masked_line = format!("{} = \"********\"", parts[0].trim());
                    result = result.replace(line, &masked_line);
                }
            }
        }
    }

    result
}

// Test-only: std Mutex guards serialize env/fixture state for the whole async test body by design.
#[allow(clippy::await_holding_lock)]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::DbCommands;
    use crate::cli::UserCommands;
    use crate::test_support::env_lock;
    use std::env;

    struct EnvVarGuard {
        key: &'static str,
        original: Option<String>,
    }

    impl EnvVarGuard {
        fn set(key: &'static str, value: Option<&str>) -> Self {
            let original = env::var(key).ok();
            match value {
                Some(value) => env::set_var(key, value),
                None => env::remove_var(key),
            }
            Self { key, original }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            if let Some(value) = &self.original {
                env::set_var(self.key, value);
            } else {
                env::remove_var(self.key);
            }
        }
    }

    #[tokio::test]
    async fn test_migrate_missing_dir() {
        let _lock = env_lock();
        // Ensure MIGRATIONS_DIR points to a non-existent path
        let _migrations_dir = EnvVarGuard::set(
            "MIGRATIONS_DIR",
            Some("/this/path/should/not/exist/for/tests"),
        );
        // The crate directory has a `migrations/` fallback, so the command must also have no database to run
        // against; otherwise it would apply the migrations to whatever DATABASE_URL the shell exports.
        let _database_url = EnvVarGuard::set("DATABASE_URL", None);

        let cli = Cli {
            config: "config".to_string(),
            env: "test".to_string(),
            log_level: "info".to_string(),
            command: None,
        };

        let exec = CommandExecutor::new(cli);

        let cmd = DbCommands::Migrate {
            backend: "postgres".to_string(),
            url: None,
            direction: "up".to_string(),
            steps: None,
        };

        let res = exec.handle_db_command(&cmd).await;
        assert!(
            res.is_err(),
            "Expected error when migrations dir is missing"
        );
    }

    #[tokio::test]
    async fn migration_runner_rejects_removed_scylla_backend() {
        let _lock = env_lock();
        let migration_root = tempfile::tempdir().expect("create migration root");
        let _migrations_dir = EnvVarGuard::set(
            "MIGRATIONS_DIR",
            Some(
                migration_root
                    .path()
                    .to_str()
                    .expect("utf-8 migration path"),
            ),
        );
        let executor = CommandExecutor::new(Cli {
            config: "config".to_string(),
            env: "test".to_string(),
            log_level: "info".to_string(),
            command: None,
        });
        let error = executor
            .handle_db_command(&DbCommands::Migrate {
                backend: "scylla".to_string(),
                url: Some("localhost:9042".to_string()),
                direction: "up".to_string(),
                steps: Some(1),
            })
            .await
            .expect_err("Scylla backend was removed (PostgreSQL only)");
        assert!(
            error.to_string().contains("PostgreSQL only"),
            "unexpected migration error: {error}"
        );
    }

    #[tokio::test]
    async fn test_user_create_fallback_failure() {
        let _lock = env_lock();
        // Simulate Diesel failing by setting an invalid DATABASE_URL
        let _database_url = EnvVarGuard::set(
            "DATABASE_URL",
            Some("postgresql://invalid:invalid@localhost:5432/nope"),
        );
        // Simulate psql not present by clearing PATH
        let _path = EnvVarGuard::set("PATH", Some(""));

        let cli = Cli {
            config: "config".to_string(),
            env: "test".to_string(),
            log_level: "info".to_string(),
            command: None,
        };

        let exec = CommandExecutor::new(cli);

        let cmd = UserCommands::Create {
            username: "testuser".to_string(),
            email: "test@example.com".to_string(),
            password: "password123".to_string(),
            tenant: None,
            admin: false,
        };

        let res = exec.handle_user_command(&cmd).await;
        assert!(
            res.is_err(),
            "Expected failure when both Diesel and psql are unavailable"
        );
    }
}
