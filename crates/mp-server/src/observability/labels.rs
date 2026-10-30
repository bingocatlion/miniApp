//! Low-cardinality label policy for metrics.

const ALLOWED_METRIC_LABELS: &[&str] = &[
    "app_scope",
    "auth_state",
    "chat_type",
    "consumer_group",
    "db_backend",
    "direction",
    "error_type",
    "method",
    "operation",
    "redis_mode",
    "repository",
    "route",
    "rpc_method",
    "rpc_method_id",
    "service",
    "status",
    "topic",
];

const DENIED_METRIC_LABELS: &[&str] = &[
    "app_id",
    "device_id",
    "email",
    "file_id",
    "filename",
    "message_id",
    "phone",
    "storage_path",
    "tenant_id",
    "token",
    "trace_id",
    "user_id",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatabaseBackendLabel {
    Postgres,
    Mysql,
    Sqlite,
    Mongodb,
    Scylladb,
    Foundationdb,
}

impl DatabaseBackendLabel {
    /// Normalize database backend config values into stable metric label values.
    pub fn from_config_value(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "postgres" | "postgresql" | "pg" | "diesel" | "diesel-postgres" => Some(Self::Postgres),
            "mysql" | "mariadb" => Some(Self::Mysql),
            "sqlite" | "sqlite3" => Some(Self::Sqlite),
            "mongo" | "mongodb" => Some(Self::Mongodb),
            "scylla" | "scylladb" | "scylla-db" => Some(Self::Scylladb),
            "fdb" | "foundationdb" | "foundation-db" => Some(Self::Foundationdb),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Postgres => "postgres",
            Self::Mysql => "mysql",
            Self::Sqlite => "sqlite",
            Self::Mongodb => "mongodb",
            Self::Scylladb => "scylladb",
            Self::Foundationdb => "foundationdb",
        }
    }
}

pub fn is_allowed_metric_label(label: &str) -> bool {
    let normalized = label.trim().to_ascii_lowercase();
    if DENIED_METRIC_LABELS.contains(&normalized.as_str()) {
        return false;
    }
    ALLOWED_METRIC_LABELS.contains(&normalized.as_str())
}

pub fn normalize_chat_type(chat_type: &str) -> &'static str {
    match chat_type.trim().to_ascii_lowercase().as_str() {
        "private" | "dialog" => "private",
        "group" => "group",
        "channel" => "channel",
        "secret" | "e2ee" => "secret",
        _ => "other",
    }
}
