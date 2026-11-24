#![allow(dead_code)]

//! Quickwit 审计日志实现
//!
//! Quickwit 是一个云原生的日志搜索引擎，适合存储和查询大量审计日志

use async_trait::async_trait;
use reqwest::Client;
use serde_json::json;

use super::models::{AuditLog, AuditLogError, AuditLogQuery};
use super::traits::AuditLogger;
use crate::config::QuickwitConfig;

/// Quickwit 审计日志记录器
pub struct QuickwitAuditLogger {
    client: Client,
    endpoint: String,
    index: String,
}

impl QuickwitAuditLogger {
    /// 创建新的 Quickwit 日志记录器（使用环境变量）
    pub async fn new() -> Result<Self, AuditLogError> {
        let config = QuickwitConfig::default();
        Self::with_config(&config).await
    }

    /// 使用指定配置创建 Quickwit 日志记录器
    pub async fn with_config(config: &QuickwitConfig) -> Result<Self, AuditLogError> {
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .map_err(|e| AuditLogError::Connection(e.to_string()))?;

        let logger = Self {
            client,
            endpoint: config.url.clone(),
            index: config.index.clone(),
        };

        // 确保索引存在
        logger.ensure_index().await?;

        Ok(logger)
    }

    /// 确保索引存在
    async fn ensure_index(&self) -> Result<(), AuditLogError> {
        let index_config = json!({
            "version": "0.8",
            "index_id": self.index,
            "doc_mapping": {
                "field_mappings": [
                    {
                        "name": "id",
                        "type": "text",
                        "tokenizer": "raw",
                        "fast": true
                    },
                    {
                        "name": "tenant_id",
                        "type": "text",
                        "tokenizer": "raw",
                        "fast": true
                    },
                    {
                        "name": "platform_id",
                        "type": "text",
                        "tokenizer": "raw",
                        "fast": true
                    },
                    {
                        "name": "user_id",
                        "type": "text",
                        "tokenizer": "raw",
                        "fast": true
                    },
                    {
                        "name": "action",
                        "type": "text",
                        "tokenizer": "raw",
                        "fast": true
                    },
                    {
                        "name": "resource_type",
                        "type": "text",
                        "tokenizer": "raw",
                        "fast": true
                    },
                    {
                        "name": "resource_id",
                        "type": "text",
                        "tokenizer": "raw"
                    },
                    {
                        "name": "success",
                        "type": "bool"
                    },
                    {
                        "name": "ip_address",
                        "type": "text",
                        "tokenizer": "raw"
                    },
                    {
                        "name": "user_agent",
                        "type": "text"
                    },
                    {
                        "name": "details",
                        "type": "json"
                    },
                    {
                        "name": "error_message",
                        "type": "text"
                    },
                    {
                        "name": "created_at",
                        "type": "datetime",
                        "input_formats": ["rfc3339"],
                        "output_format": "rfc3339",
                        "fast": true
                    }
                ],
                "timestamp_field": "created_at"
            },
            "search_settings": {
                "default_search_fields": ["action", "resource_type", "ip_address"]
            },
            "indexing_settings": {
                "commit_timeout_secs": 10
            }
        });

        let url = format!("{}/api/v1/indexes", self.endpoint);

        // 尝试创建索引，如果已存在则忽略错误
        let response = self.client.post(&url).json(&index_config).send().await;

        match response {
            Ok(resp) => {
                if resp.status().is_success() || resp.status().as_u16() == 409 {
                    // 成功创建或已存在
                    Ok(())
                } else {
                    let error_text = resp.text().await.unwrap_or_default();
                    // 如果是索引已存在的错误，忽略
                    if error_text.contains("already exists") {
                        Ok(())
                    } else {
                        log::warn!("Failed to create Quickwit index: {}", error_text);
                        Ok(()) // 不阻止启动
                    }
                }
            }
            Err(e) => {
                log::warn!("Failed to connect to Quickwit: {}", e);
                Ok(()) // 不阻止启动，但记录警告
            }
        }
    }

    /// 构建 NDJSON 格式的文档
    fn to_ndjson(logs: &[AuditLog]) -> String {
        logs.iter()
            .filter_map(|log| serde_json::to_string(&log.redacted()).ok())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn escape_query_term(value: &str) -> String {
        let mut escaped = String::with_capacity(value.len());
        for ch in value.chars() {
            match ch {
                '+' | '^' | '`' | ':' | '{' | '}' | '"' | '[' | ']' | '(' | ')' | '~' | '!'
                | '\\' | '*' => {
                    escaped.push('\\');
                    escaped.push(ch);
                }
                ' ' => {
                    escaped.push('\\');
                    escaped.push(' ');
                }
                _ => escaped.push(ch),
            }
        }
        escaped
    }

    fn build_query_string(query: &AuditLogQuery) -> String {
        let mut query_parts = Vec::new();

        if let Some(tenant_id) = &query.tenant_id {
            query_parts.push(format!(
                "tenant_id:{}",
                Self::escape_query_term(&tenant_id.to_string())
            ));
        }
        if let Some(platform_id) = &query.platform_id {
            query_parts.push(format!(
                "platform_id:{}",
                Self::escape_query_term(platform_id)
            ));
        }
        if let Some(user_id) = &query.user_id {
            query_parts.push(format!("user_id:{user_id}"));
        }
        if let Some(action) = &query.action {
            query_parts.push(format!(
                "action:{}",
                Self::escape_query_term(action.as_str())
            ));
        }
        if let Some(resource_type) = &query.resource_type {
            query_parts.push(format!(
                "resource_type:{}",
                Self::escape_query_term(resource_type)
            ));
        }
        if let Some(success) = query.success {
            query_parts.push(format!("success:{success}"));
        }
        if let Some(resource_id) = &query.resource_id {
            query_parts.push(format!(
                "resource_id:{}",
                Self::escape_query_term(resource_id)
            ));
        }
        if query_parts.is_empty() {
            "*".to_string()
        } else {
            query_parts.join(" AND ")
        }
    }
}

#[async_trait]
impl AuditLogger for QuickwitAuditLogger {
    async fn write(&self, log: &AuditLog) -> Result<(), AuditLogError> {
        self.write_batch(std::slice::from_ref(log)).await
    }

    async fn write_batch(&self, logs: &[AuditLog]) -> Result<(), AuditLogError> {
        if logs.is_empty() {
            return Ok(());
        }

        let url = format!("{}/api/v1/{}/ingest", self.endpoint, self.index);

        let body = Self::to_ndjson(logs);

        let response = self
            .client
            .post(&url)
            .header("Content-Type", "application/x-ndjson")
            .body(body)
            .send()
            .await
            .map_err(|e| AuditLogError::Write(e.to_string()))?;

        if response.status().is_success() {
            Ok(())
        } else {
            let error_text = response.text().await.unwrap_or_default();
            Err(AuditLogError::Write(error_text))
        }
    }

    async fn query(&self, query: &AuditLogQuery) -> Result<Vec<AuditLog>, AuditLogError> {
        let query_string = Self::build_query_string(query);

        let page = query.page.unwrap_or(1);
        let page_size = query.page_size.unwrap_or(20);
        let start_offset = (page - 1) * page_size;

        let url = format!("{}/api/v1/{}/search", self.endpoint, self.index);

        let search_request = json!({
            "query": query_string,
            "start_offset": start_offset,
            "max_hits": page_size,
            "sort_by": "-created_at"
        });

        let response = self
            .client
            .post(&url)
            .json(&search_request)
            .send()
            .await
            .map_err(|e| AuditLogError::Query(e.to_string()))?;

        if response.status().is_success() {
            let result: serde_json::Value = response
                .json()
                .await
                .map_err(|e| AuditLogError::Serialization(e.to_string()))?;

            let hits = result
                .get("hits")
                .and_then(|h| h.as_array())
                .ok_or_else(|| AuditLogError::Query("Invalid response format".to_string()))?;

            let logs: Vec<AuditLog> = hits
                .iter()
                .filter_map(|hit| serde_json::from_value(hit.clone()).ok())
                .collect();

            Ok(logs)
        } else {
            let error_text = response.text().await.unwrap_or_default();
            Err(AuditLogError::Query(error_text))
        }
    }

    async fn count(&self, query: &AuditLogQuery) -> Result<u64, AuditLogError> {
        let query_string = Self::build_query_string(query);

        let url = format!("{}/api/v1/{}/search", self.endpoint, self.index);

        let search_request = json!({
            "query": query_string,
            "max_hits": 0,
            "aggs": {
                "count": {
                    "value_count": {
                        "field": "id"
                    }
                }
            }
        });

        let response = self
            .client
            .post(&url)
            .json(&search_request)
            .send()
            .await
            .map_err(|e| AuditLogError::Query(e.to_string()))?;

        if response.status().is_success() {
            let result: serde_json::Value = response
                .json()
                .await
                .map_err(|e| AuditLogError::Serialization(e.to_string()))?;

            let count = result.get("num_hits").and_then(|n| n.as_u64()).unwrap_or(0);

            Ok(count)
        } else {
            let error_text = response.text().await.unwrap_or_default();
            Err(AuditLogError::Query(error_text))
        }
    }

    async fn health_check(&self) -> Result<(), AuditLogError> {
        let url = format!("{}/api/v1/cluster", self.endpoint);
        let response = self
            .client
            .get(&url)
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await
            .map_err(|e| {
                AuditLogError::Connection(format!("Quickwit health check failed: {}", e))
            })?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(AuditLogError::Connection(format!(
                "Quickwit returned status {}",
                response.status()
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::QuickwitAuditLogger;
    use crate::audit::models::{AuditAction, AuditLog, AuditLogQuery};
    use chrono::{DateTime, Utc};
    use uuid::Uuid;

    fn sample_query() -> AuditLogQuery {
        AuditLogQuery {
            tenant_id: Some(Uuid::parse_str("123e4567-e89b-12d3-a456-426614174000").unwrap()),
            platform_id: Some("web platform".to_string()),
            user_id: Some(42),
            action: Some(AuditAction::PermissionChange),
            resource_type: Some("resource:type".to_string()),
            resource_id: Some("res(id)".to_string()),
            success: Some(true),
            start_time: Some(DateTime::<Utc>::from_timestamp_millis(1).unwrap()),
            end_time: None,
            page: Some(1),
            page_size: Some(20),
        }
    }

    #[test]
    fn build_query_string_escapes_reserved_characters() {
        let query = sample_query();

        let query_string = QuickwitAuditLogger::build_query_string(&query);

        assert!(query_string.contains("tenant_id:123e4567-e89b-12d3-a456-426614174000"));
        assert!(query_string.contains("platform_id:web\\ platform"));
        assert!(query_string.contains("action:permission_change"));
        assert!(query_string.contains("resource_type:resource\\:type"));
        assert!(query_string.contains("resource_id:res\\(id\\)"));
        assert!(query_string.contains("success:true"));
    }

    #[test]
    fn build_query_string_defaults_to_wildcard_when_empty() {
        let query = AuditLogQuery::default();

        assert_eq!(QuickwitAuditLogger::build_query_string(&query), "*");
    }

    /// The actual ingestion body contains masks even when a caller uses the logger directly.
    #[test]
    fn should_redact_credentials_when_serializing_quickwit_ingestion() {
        let entry = AuditLog::new(
            Uuid::from_u128(7),
            42,
            AuditAction::Update,
            "app".into(),
            None,
        )
        .with_details(serde_json::json!({"secret": "fixture-opaque", "note": "got mphu_fixture"}));

        let ndjson = QuickwitAuditLogger::to_ndjson(&[entry]);

        let row: serde_json::Value = serde_json::from_str(&ndjson).unwrap();
        assert_eq!(row["details"]["secret"], "[REDACTED]");
        assert_eq!(row["details"]["note"], "got [REDACTED]");
    }
}
