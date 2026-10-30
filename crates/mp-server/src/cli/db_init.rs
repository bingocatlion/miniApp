#![allow(dead_code)]

//! 数据库初始化模块
//!
//! 提供 PostgreSQL 与审计索引（Quickwit）的初始化功能（迁移 S2：仅 PostgreSQL）

use std::io::{self, Write};
use std::path::Path;
use std::process::Command;

/// 数据库初始化错误
#[derive(Debug, thiserror::Error)]
pub enum DbInitError {
    #[error("Unsupported database backend: {0}")]
    UnsupportedBackend(String),

    #[error("Connection failed: {0}")]
    ConnectionFailed(String),

    #[error("Initialization failed: {0}")]
    InitializationFailed(String),

    #[error("Script not found: {0}")]
    ScriptNotFound(String),

    #[error("IO error: {0}")]
    IoError(#[from] io::Error),

    #[error("Command execution failed: {0}")]
    CommandFailed(String),
}

/// Backend names removed by migration S2 (PostgreSQL-only); rejected with an explicit error.
const REMOVED_DATABASE_BACKENDS: &[&str] = &[
    "mysql",
    "mariadb",
    "sqlite",
    "sqlite3",
    "scylla",
    "scylladb",
    "cassandra",
    "mongodb",
    "mongo",
    "foundationdb",
    "fdb",
];

/// 数据库后端类型（迁移 S2 起仅支持 PostgreSQL）
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DatabaseBackend {
    Postgres,
}

impl DatabaseBackend {
    /// Parse a backend name; only PostgreSQL aliases are accepted.
    // Inherent parser kept for existing callers; a FromStr impl would change its signature/import requirements.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Result<Self, DbInitError> {
        let normalized = s.to_lowercase();
        let parsed = match normalized.as_str() {
            "postgres" | "postgresql" | "pg" => Ok(Self::Postgres),
            other if REMOVED_DATABASE_BACKENDS.contains(&other) => Err(
                DbInitError::UnsupportedBackend(format!("{s} (removed: PostgreSQL only)")),
            ),
            _ => Err(DbInitError::UnsupportedBackend(s.to_string())),
        };
        log::debug!("DatabaseBackend::from_str input={s} ok={}", parsed.is_ok());
        parsed
    }

    /// Init script file name under the scripts directory.
    pub fn script_name(&self) -> &'static str {
        match self {
            Self::Postgres => "init_postgres.sql",
        }
    }

    /// Default connection URL for local development.
    pub fn default_url(&self) -> &'static str {
        match self {
            Self::Postgres => "postgresql://postgres:password@localhost:5432/mp",
        }
    }
}

/// 审计日志后端类型
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AuditBackend {
    Quickwit,
}

impl AuditBackend {
    // Inherent parser kept for existing callers; a FromStr impl would change its signature/import requirements.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Result<Self, DbInitError> {
        match s.to_lowercase().as_str() {
            "quickwit" | "qw" => Ok(Self::Quickwit),
            _ => Err(DbInitError::UnsupportedBackend(s.to_string())),
        }
    }

    pub fn default_url(&self) -> &'static str {
        match self {
            Self::Quickwit => "http://localhost:7280",
        }
    }
}

/// 数据库初始化器
pub struct DbInitializer {
    scripts_dir: String,
}

impl Default for DbInitializer {
    fn default() -> Self {
        Self::new()
    }
}

impl DbInitializer {
    pub fn new() -> Self {
        Self {
            scripts_dir: "deploy/init".to_string(),
        }
    }

    pub fn with_scripts_dir(mut self, dir: &str) -> Self {
        self.scripts_dir = dir.to_string();
        self
    }

    /// 获取初始化脚本路径
    fn get_script_path(&self, filename: &str) -> Result<String, DbInitError> {
        let primary = format!("{}/{}", self.scripts_dir, filename);
        if Path::new(&primary).exists() {
            return Ok(primary);
        }

        let fallback = format!("backend/{}/{}", self.scripts_dir, filename);
        if Path::new(&fallback).exists() {
            return Ok(fallback);
        }

        let manifest_relative = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(&self.scripts_dir)
            .join(filename);
        if manifest_relative.exists() {
            return Ok(manifest_relative.to_string_lossy().to_string());
        }

        Err(DbInitError::ScriptNotFound(primary))
    }

    /// 读取初始化脚本内容
    pub fn read_script(&self, backend: DatabaseBackend) -> Result<String, DbInitError> {
        let path = self.get_script_path(backend.script_name())?;
        std::fs::read_to_string(&path).map_err(DbInitError::IoError)
    }

    /// 初始化 PostgreSQL 数据库
    pub fn init_postgres(&self, url: &str, dry_run: bool) -> Result<(), DbInitError> {
        let script_path = self.get_script_path("init_postgres.sql")?;

        if dry_run {
            println!("Would execute: psql {} -f {}", url, script_path);
            let content = std::fs::read_to_string(&script_path)?;
            println!("\n--- SQL Script ---\n{}\n--- End Script ---", content);
            return Ok(());
        }

        println!("Initializing PostgreSQL database...");

        let output = Command::new("psql")
            .arg(url)
            .arg("-f")
            .arg(&script_path)
            .output()?;

        if output.status.success() {
            println!("PostgreSQL initialized successfully!");
            println!("{}", String::from_utf8_lossy(&output.stdout));
            Ok(())
        } else {
            Err(DbInitError::CommandFailed(
                String::from_utf8_lossy(&output.stderr).to_string(),
            ))
        }
    }

    /// 重置 PostgreSQL 数据库
    pub fn reset_postgres(&self, url: &str, dry_run: bool) -> Result<(), DbInitError> {
        let sql = "DROP SCHEMA IF EXISTS public CASCADE; CREATE SCHEMA public;";

        if dry_run {
            println!("Would execute: psql {} -c \"{}\"", url, sql);
            return Ok(());
        }

        println!("Resetting PostgreSQL database...");

        let output = Command::new("psql").arg(url).arg("-c").arg(sql).output()?;

        if output.status.success() {
            println!("PostgreSQL reset successfully!");
            println!("{}", String::from_utf8_lossy(&output.stdout));
            Ok(())
        } else {
            Err(DbInitError::CommandFailed(
                String::from_utf8_lossy(&output.stderr).to_string(),
            ))
        }
    }

    /// 初始化 Quickwit 审计日志索引
    pub fn init_quickwit(&self, url: &str, dry_run: bool) -> Result<(), DbInitError> {
        let script_path = self.get_script_path("init_quickwit.sh")?;

        if dry_run {
            println!(
                "Would execute: QUICKWIT_URL={} bash {} create",
                url, script_path
            );
            return Ok(());
        }

        println!("Initializing Quickwit audit log index...");

        let output = Command::new("bash")
            .arg(&script_path)
            .arg("create")
            .env("QUICKWIT_URL", url)
            .output()?;

        if output.status.success() {
            println!("Quickwit initialized successfully!");
            println!("{}", String::from_utf8_lossy(&output.stdout));
            Ok(())
        } else {
            Err(DbInitError::CommandFailed(
                String::from_utf8_lossy(&output.stderr).to_string(),
            ))
        }
    }

    /// 初始化数据库（根据后端类型自动选择）
    pub fn init(
        &self,
        backend: DatabaseBackend,
        url: &str,
        dry_run: bool,
    ) -> Result<(), DbInitError> {
        match backend {
            DatabaseBackend::Postgres => self.init_postgres(url, dry_run),
        }
    }

    /// 重置数据库（根据后端类型自动选择）
    pub fn reset(
        &self,
        backend: DatabaseBackend,
        url: &str,
        dry_run: bool,
    ) -> Result<(), DbInitError> {
        match backend {
            DatabaseBackend::Postgres => self.reset_postgres(url, dry_run),
        }
    }

    /// 初始化审计日志后端
    pub fn init_audit(
        &self,
        backend: AuditBackend,
        url: &str,
        dry_run: bool,
    ) -> Result<(), DbInitError> {
        match backend {
            AuditBackend::Quickwit => self.init_quickwit(url, dry_run),
        }
    }
}

/// 确认操作
pub fn confirm(message: &str) -> bool {
    print!("{} [y/N]: ", message);
    io::stdout().flush().unwrap();

    let mut input = String::new();
    io::stdin().read_line(&mut input).unwrap();

    matches!(input.trim().to_lowercase().as_str(), "y" | "yes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_database_backend_from_str() {
        assert_eq!(
            DatabaseBackend::from_str("postgres").unwrap(),
            DatabaseBackend::Postgres
        );
        assert_eq!(
            DatabaseBackend::from_str("PostgreSQL").unwrap(),
            DatabaseBackend::Postgres
        );
    }

    #[test]
    fn removed_database_backends_are_rejected_explicitly() {
        for name in ["mysql", "sqlite", "scylla", "mongodb", "fdb"] {
            let error =
                DatabaseBackend::from_str(name).expect_err("non-PG backend must be rejected");
            assert!(
                error.to_string().contains("PostgreSQL only"),
                "unexpected error for {name}: {error}"
            );
        }
        assert!(DatabaseBackend::from_str("oracle").is_err());
    }
}
