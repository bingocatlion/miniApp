use crate::audit::{AuditLog, AuditLogError, AuditLogQuery, AuditLogger};
use crate::config::FileLogConfig;
use async_trait::async_trait;
use std::path::Path;
use tokio::fs::{File, OpenOptions};
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

/// 文件审计日志记录器
pub struct FileAuditLogger {
    file: Mutex<File>,
    path: String,
}

impl FileAuditLogger {
    /// Persists one committed source record as a JSONL line before acknowledging delivery.
    #[cfg(feature = "diesel-backend")]
    pub(super) async fn write_mirror_record(
        &self,
        record: &serde_json::Value,
    ) -> Result<(), AuditLogError> {
        let mut line =
            serde_json::to_vec(record).map_err(|e| AuditLogError::Serialization(e.to_string()))?;
        line.push(b'\n');
        let mut file = self.file.lock().await;
        file.write_all(&line)
            .await
            .map_err(|e| AuditLogError::Write(e.to_string()))?;
        file.sync_data()
            .await
            .map_err(|e| AuditLogError::Write(e.to_string()))
    }

    /// 创建新的文件审计日志记录器
    pub async fn new(config: &FileLogConfig) -> Result<Self, AuditLogError> {
        // 确保目录存在
        if let Some(parent) = Path::new(&config.path).parent() {
            tokio::fs::create_dir_all(parent).await.map_err(|e| {
                AuditLogError::Configuration(format!("Failed to create audit log directory: {}", e))
            })?;
        }

        // 打开文件（追加模式）
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&config.path)
            .await
            .map_err(|e| {
                AuditLogError::Configuration(format!("Failed to open audit log file: {}", e))
            })?;

        Ok(Self {
            file: Mutex::new(file),
            path: config.path.clone(),
        })
    }

    fn matches_query(log: &AuditLog, query: &AuditLogQuery) -> bool {
        if let Some(tenant_id) = query.tenant_id {
            if log.tenant_id != tenant_id {
                return false;
            }
        }
        if let Some(platform_id) = query.platform_id.as_ref() {
            if log.platform_id.as_ref() != Some(platform_id) {
                return false;
            }
        }
        if let Some(user_id) = query.user_id {
            if log.user_id != user_id {
                return false;
            }
        }
        if let Some(action) = query.action {
            if log.action != action {
                return false;
            }
        }
        if let Some(resource_type) = query.resource_type.as_ref() {
            if &log.resource_type != resource_type {
                return false;
            }
        }
        if let Some(resource_id) = query.resource_id.as_ref() {
            if log.resource_id.as_ref() != Some(resource_id) {
                return false;
            }
        }
        if let Some(success) = query.success {
            if log.success != success {
                return false;
            }
        }
        if let Some(start_time) = query.start_time {
            if log.created_at < start_time {
                return false;
            }
        }
        if let Some(end_time) = query.end_time {
            if log.created_at > end_time {
                return false;
            }
        }
        true
    }

    async fn load_filtered_logs(
        &self,
        query: &AuditLogQuery,
    ) -> Result<Vec<AuditLog>, AuditLogError> {
        let content = match tokio::fs::read_to_string(&self.path).await {
            Ok(value) => value,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(AuditLogError::Query(err.to_string())),
        };

        let mut logs = content
            .lines()
            .filter_map(|line| serde_json::from_str::<AuditLog>(line).ok())
            .filter(|log| Self::matches_query(log, query))
            .collect::<Vec<_>>();

        logs.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then(right.id.cmp(&left.id))
        });

        Ok(logs)
    }
}

#[async_trait]
impl AuditLogger for FileAuditLogger {
    /// Checks the configured destination can be opened for append without creating or writing it.
    async fn health_check(&self) -> Result<(), AuditLogError> {
        let metadata = tokio::fs::metadata(&self.path).await.map_err(|e| {
            AuditLogError::Connection(format!("Audit log file inaccessible: {}", e))
        })?;
        if !metadata.is_file() {
            return Err(AuditLogError::Connection(
                "audit destination is not a regular file".into(),
            ));
        }
        OpenOptions::new()
            .append(true)
            .open(&self.path)
            .await
            .map_err(|e| AuditLogError::Connection(format!("Audit log append failed: {e}")))?;
        tracing::debug!("file audit health checked");
        Ok(())
    }

    async fn write(&self, log: &AuditLog) -> Result<(), AuditLogError> {
        self.write_batch(std::slice::from_ref(log)).await
    }

    async fn write_batch(&self, logs: &[AuditLog]) -> Result<(), AuditLogError> {
        let mut buffer = String::new();
        for log in logs {
            let line = serde_json::to_string(&log.redacted())
                .map_err(|e| AuditLogError::Serialization(e.to_string()))?;
            buffer.push_str(&line);
            buffer.push('\n');
        }

        let mut file = self.file.lock().await;
        file.write_all(buffer.as_bytes())
            .await
            .map_err(|e| AuditLogError::Write(e.to_string()))?;
        file.flush()
            .await
            .map_err(|e| AuditLogError::Write(e.to_string()))?;

        Ok(())
    }

    async fn query(&self, _query: &AuditLogQuery) -> Result<Vec<AuditLog>, AuditLogError> {
        let mut logs = self.load_filtered_logs(_query).await?;
        if let Some(page_size) = _query.page_size {
            let page = _query.page.unwrap_or(1).max(1);
            let start = ((page - 1) * page_size) as usize;
            let end = start.saturating_add(page_size as usize);
            if start >= logs.len() {
                return Ok(Vec::new());
            }
            logs = logs.into_iter().skip(start).take(end - start).collect();
        }
        Ok(logs)
    }

    async fn count(&self, _query: &AuditLogQuery) -> Result<u64, AuditLogError> {
        let logs = self.load_filtered_logs(_query).await?;
        Ok(logs.len() as u64)
    }
}
