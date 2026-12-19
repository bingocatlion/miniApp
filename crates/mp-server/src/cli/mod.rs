//! CLI 命令行模块
//!
//! 提供命令行启动入口，包括服务器启动、数据库初始化等命令

pub mod commands;
pub mod db_init;
#[cfg(feature = "diesel-backend")]
mod seed;

use clap::{Parser, Subcommand};

/// Owl Server CLI
#[derive(Parser, Clone)]
#[command(name = "mp-server")]
#[command(author = "Owl Team")]
#[command(version = "0.1.0")]
#[command(about = "Owl Server and Management CLI", long_about = None)]
#[command(propagate_version = true)]
pub struct Cli {
    /// 配置文件路径
    #[arg(short, long, default_value = "config")]
    pub config: String,

    /// 运行环境 (development, production, test)
    #[arg(short, long, env = "RUN_MODE", default_value = "development")]
    pub env: String,

    /// 日志级别 (trace, debug, info, warn, error)
    #[arg(long, default_value = "info")]
    pub log_level: String,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

/// 可用的子命令
#[derive(Subcommand, Clone)]
pub enum Commands {
    /// 启动 HTTP 服务器
    Serve {
        /// 服务器主机地址
        #[arg(short = 'H', long, default_value = "127.0.0.1")]
        host: String,

        /// 服务器端口
        #[arg(short, long, default_value = "8080")]
        port: u16,

        /// 工作线程数
        #[arg(short, long)]
        workers: Option<usize>,
    },

    /// 数据库管理命令
    Db {
        #[command(subcommand)]
        command: DbCommands,
    },

    /// 用户管理命令
    User {
        #[command(subcommand)]
        command: UserCommands,
    },

    /// 配置管理命令
    Config {
        #[command(subcommand)]
        command: ConfigCommands,
    },

    /// 搜索索引管理命令
    #[cfg(feature = "diesel-backend")]
    Index {
        #[command(subcommand)]
        command: IndexCommands,
    },

    /// Prepare demonstration identities in a non-production database.
    #[cfg(feature = "diesel-backend")]
    Seed {
        #[command(subcommand)]
        command: SeedCommands,
    },

    /// 管理宿主的 IM 协议接入
    #[cfg(all(feature = "im", feature = "diesel-backend"))]
    Im {
        #[command(subcommand)]
        command: ImCommands,
    },

    /// 生成密码哈希
    HashPassword {
        /// 要哈希的密码
        password: String,
    },

    /// 列出本构建挂载的 catalog 方法（f1 覆盖率报告读取 `--json` 输出）
    Routes {
        /// 以 JSON 数组输出 `[{"surface","id"}]`
        #[arg(long)]
        json: bool,
    },
}

/// Non-production fixture commands.
#[cfg(feature = "diesel-backend")]
#[derive(Subcommand, Clone)]
pub enum SeedCommands {
    /// Provision local developer, tenant, and operations consoles with seeded menus.
    ConsoleDemo,
    /// Provision an isolated native Web IM host and three local test accounts.
    #[cfg(feature = "im")]
    StandaloneWebIm,
    /// Provision the Dimina sample app's tenant, host, and optional sample release.
    SampleApp {
        /// Publish the compiled sample ZIP with its adjacent config.json.
        #[cfg(feature = "miniapp-distribution")]
        #[arg(long)]
        package: Option<std::path::PathBuf>,
        /// Enroll the production host in IM and provision two demo users.
        #[cfg(feature = "im")]
        #[arg(long)]
        with_im: bool,
    },
}

/// IM 运维子命令
#[cfg(all(feature = "im", feature = "diesel-backend"))]
#[derive(Subcommand, Clone)]
pub enum ImCommands {
    /// 为宿主与环境启用稳定的 IM app ID
    EnableHost {
        /// 宿主公开引用
        host_ref: String,
        /// 宿主凭据环境
        #[arg(long = "env", value_parser = ["sandbox", "production"])]
        environment: String,
    },
}

/// 搜索索引子命令
#[cfg(feature = "diesel-backend")]
#[derive(Subcommand, Clone)]
pub enum IndexCommands {
    /// 提交租户索引重建请求
    Rebuild {
        /// 租户公开引用
        #[arg(long)]
        tenant: String,
        /// 索引类型（miniapps、versions、orgs）
        #[arg(long, value_parser = parse_search_index)]
        index: crate::search_index::IndexKind,
    },
}

/// Parses the same index types accepted by the search worker.
#[cfg(feature = "diesel-backend")]
fn parse_search_index(value: &str) -> Result<crate::search_index::IndexKind, &'static str> {
    crate::search_index::IndexKind::from_name(value).ok_or("expected miniapps, versions, or orgs")
}

/// 数据库子命令
#[derive(Subcommand, Clone)]
pub enum DbCommands {
    /// 初始化数据库
    Init {
        /// 数据库类型（仅 postgres；迁移 S2 已移除其他后端）
        #[arg(short, long, default_value = "postgres")]
        backend: String,

        /// 数据库连接 URL
        #[arg(short, long)]
        url: Option<String>,

        /// 跳过确认
        #[arg(short = 'y', long)]
        yes: bool,

        /// 只生成 SQL，不执行
        #[arg(long)]
        dry_run: bool,
    },

    /// 运行数据库迁移
    Migrate {
        /// 数据库类型
        #[arg(short, long, default_value = "postgres")]
        backend: String,

        /// 数据库连接 URL
        #[arg(short, long)]
        url: Option<String>,

        /// 迁移方向 (up, down)
        #[arg(long, default_value = "up")]
        direction: String,

        /// 迁移步数
        #[arg(long)]
        steps: Option<u32>,
    },

    /// 重置数据库 (危险！)
    Reset {
        /// 数据库类型
        #[arg(short, long, default_value = "postgres")]
        backend: String,

        /// 数据库连接 URL
        #[arg(short, long)]
        url: Option<String>,

        /// 跳过确认
        #[arg(short = 'y', long)]
        yes: bool,

        /// 只展示将执行的重置动作，不实际执行
        #[arg(long)]
        dry_run: bool,
    },

    /// 查看数据库状态
    Status {
        /// 数据库类型
        #[arg(short, long, default_value = "postgres")]
        backend: String,

        /// 数据库连接 URL
        #[arg(short, long)]
        url: Option<String>,
    },

    /// 初始化审计日志索引
    InitAudit {
        /// 审计后端类型 (quickwit)
        #[arg(short, long, default_value = "quickwit")]
        backend: String,

        /// Quickwit 服务 URL
        #[arg(short, long)]
        url: Option<String>,

        /// 跳过确认
        #[arg(short = 'y', long)]
        yes: bool,
    },

    /// 导出数据库
    Export {
        /// 数据库类型
        #[arg(short, long, default_value = "postgres")]
        backend: String,

        /// 输出文件路径
        #[arg(short, long)]
        output: String,

        /// 导出格式 (sql, json, csv)
        #[arg(short, long, default_value = "sql")]
        format: String,
    },

    /// 导入数据
    Import {
        /// 数据库类型
        #[arg(short, long, default_value = "postgres")]
        backend: String,

        /// 输入文件路径
        #[arg(short, long)]
        input: String,
    },
}

/// 用户管理子命令
#[derive(Subcommand, Clone)]
pub enum UserCommands {
    /// 创建用户
    Create {
        /// 用户名
        #[arg(short, long)]
        username: String,

        /// 邮箱
        #[arg(short, long)]
        email: String,

        /// 密码
        #[arg(short, long)]
        password: String,

        /// 租户 ID
        #[arg(short, long)]
        tenant: Option<String>,

        /// 是否为管理员
        #[arg(long)]
        admin: bool,
    },

    /// 重置用户密码
    ResetPassword {
        /// 用户名或邮箱
        #[arg(short, long)]
        user: String,

        /// 新密码
        #[arg(short, long)]
        password: String,
    },

    /// 列出用户
    List {
        /// 租户 ID
        #[arg(short, long)]
        tenant: Option<String>,

        /// 限制数量
        #[arg(short, long, default_value = "50")]
        limit: u32,
    },
}

/// 配置管理子命令
#[derive(Subcommand, Clone)]
pub enum ConfigCommands {
    /// 显示当前配置
    Show {
        /// 显示敏感信息
        #[arg(long)]
        show_secrets: bool,
    },

    /// 验证配置文件
    Validate,

    /// 生成配置模板
    Generate {
        /// 输出文件路径
        #[arg(short, long, default_value = "config/local.toml")]
        output: String,
    },
}
