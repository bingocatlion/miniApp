//! 数据库 Schema 迁移管理（§4）

#[cfg(not(target_arch = "wasm32"))]
use crate::errors::SdkError;

/// 单个迁移定义
pub struct Migration {
    pub version: i32,
    pub description: &'static str,
    pub up_sql: &'static str,
}

/// 数据库迁移管理器
pub struct MigrationManager {
    migrations: Vec<Migration>,
}

impl Default for MigrationManager {
    fn default() -> Self {
        Self::new()
    }
}

impl MigrationManager {
    pub fn new() -> Self {
        let mut mgr = Self {
            migrations: Vec::new(),
        };
        mgr.register_all();
        mgr
    }

    fn register_all(&mut self) {
        self.migrations.push(Migration {
            version: 1,
            description: "Initial schema - all tables",
            up_sql: include_str!("../migrations/v001_initial.sql"),
        });
        self.migrations.push(Migration {
            version: 2,
            description: "AppID multi-tenant support - add app_id column to all tables",
            up_sql: include_str!("../migrations/v002_app_id.sql"),
        });
        self.migrations.push(Migration {
            version: 3,
            description: "AppID scope for updates_state/channel_pts_state",
            up_sql: include_str!("../migrations/v003_app_id_state_scope.sql"),
        });
        self.migrations.push(Migration {
            version: 4,
            description: "Dialogs composite PK (app_id, peer_type, peer_id)",
            up_sql: include_str!("../migrations/v004_dialogs_composite_pk.sql"),
        });
        self.migrations.push(Migration {
            version: 5,
            description: "Authenticated Wire2 device cursors",
            up_sql: include_str!("../migrations/v005_envelope_sync_scope.sql"),
        });
        self.migrations.push(Migration {
            version: 6,
            description: "Authenticated Wire2 state entries",
            up_sql: include_str!("../migrations/v006_envelope_state_entries.sql"),
        });
        self.migrations.push(Migration {
            version: 7,
            description: "Authenticated Wire2 dialog cache",
            up_sql: include_str!("../migrations/v007_envelope_dialog_records.sql"),
        });
        self.migrations.push(Migration {
            version: 8,
            description: "Authenticated Wire2 canonical history cache",
            up_sql: include_str!("../migrations/v008_envelope_history_records.sql"),
        });
        self.migrations.push(Migration {
            version: 9,
            description: "Confirmed Wire2 device inbox positions",
            up_sql: include_str!("../migrations/v009_envelope_acked_qts.sql"),
        });
        self.migrations.push(Migration {
            version: 10,
            description: "Scoped basic-group history keys",
            up_sql: include_str!("../migrations/v010_envelope_group_history_keys.sql"),
        });
    }

    /// 执行所有待执行的迁移
    #[cfg(not(target_arch = "wasm32"))]
    pub fn run_pending(
        &self,
        conn: &rusqlite::Connection,
        current_version: i32,
    ) -> std::result::Result<(), SdkError> {
        for migration in &self.migrations {
            if migration.version > current_version {
                conn.execute_batch(migration.up_sql).map_err(|e| {
                    SdkError::InternalError(format!(
                        "Migration v{} ({}) failed: {}",
                        migration.version, migration.description, e
                    ))
                })?;
                conn.execute(
                    "INSERT INTO schema_migrations (version, description, applied_at) VALUES (?1, ?2, strftime('%s','now'))",
                    rusqlite::params![migration.version, migration.description],
                ).map_err(|e| SdkError::InternalError(e.to_string()))?;
                tracing::info!(
                    "Applied migration v{}: {}",
                    migration.version,
                    migration.description
                );
            }
        }
        Ok(())
    }
}
