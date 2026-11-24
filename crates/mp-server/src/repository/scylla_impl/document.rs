//! ScyllaDB Document Repository 原生实现
//!
//! 使用独立 CQL 表存储文档元数据，充分利用 ScyllaDB 的列存查询能力。

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use uuid::Uuid;

use crate::repository::{
    document_repository_slow_query_threshold, log_document_repository_slow_operation,
    DocumentEntity, DocumentFilter, DocumentRepository, DocumentType, NewDocumentEntity,
    PagedResult, Pagination, RepositoryError, UpdateDocumentEntity,
};

/// ScyllaDB Document Repository
#[derive(Clone)]
pub struct ScyllaDocumentRepository {
    session: Arc<Session>,
}

/// CQL 查询行映射 (按 SELECT 列顺序)
type DocumentRow = (
    Uuid,                  // id
    i64,                   // app_id
    String,                // document_id
    Uuid,                  // file_id
    Option<String>,        // decrypt_key
    String,                // doc_type
    i64,                   // creator_id
    Option<String>,        // metadata (JSON string)
    Option<String>,        // description
    DateTime<Utc>,         // created_at
    DateTime<Utc>,         // updated_at
    Option<DateTime<Utc>>, // deleted_at
);

const SELECT_COLUMNS: &str = "id, app_id, document_id, file_id, decrypt_key, \
    doc_type, creator_id, metadata, description, created_at, updated_at, deleted_at";

impl ScyllaDocumentRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    /// 初始化 documents 表结构
    pub async fn init_schema(session: &Session) -> Result<(), RepositoryError> {
        session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS documents (\
                    id uuid PRIMARY KEY,\
                    app_id bigint,\
                    document_id text,\
                    file_id uuid,\
                    decrypt_key text,\
                    doc_type text,\
                    creator_id bigint,\
                    metadata text,\
                    description text,\
                    created_at timestamp,\
                    updated_at timestamp,\
                    deleted_at timestamp\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(())
    }

    fn row_to_entity(row: DocumentRow) -> Option<DocumentEntity> {
        let (
            id,
            app_id,
            document_id,
            file_id,
            decrypt_key,
            doc_type_str,
            creator_id,
            metadata_str,
            description,
            created_at,
            updated_at,
            deleted_at,
        ) = row;

        if deleted_at.is_some() {
            return None;
        }

        let doc_type = serde_json::from_str::<DocumentType>(&format!("\"{}\"", doc_type_str))
            .unwrap_or(DocumentType::Other);

        let metadata =
            metadata_str.and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());

        Some(DocumentEntity {
            id,
            app_id,
            document_id,
            file_id,
            decrypt_key,
            doc_type,
            creator_id,
            metadata,
            description,
            created_at,
            updated_at,
            deleted_at,
        })
    }

    fn matches_filter(entity: &DocumentEntity, filter: &DocumentFilter) -> bool {
        if let Some(app_id) = filter.app_id {
            if entity.app_id != app_id {
                return false;
            }
        }
        if let Some(creator_id) = filter.creator_id {
            if entity.creator_id != creator_id {
                return false;
            }
        }
        if let Some(file_id) = filter.file_id {
            if entity.file_id != file_id {
                return false;
            }
        }
        if let Some(ref doc_type) = filter.doc_type {
            let entity_type_str = Self::enum_to_str(&entity.doc_type);
            if entity_type_str != *doc_type {
                return false;
            }
        }
        true
    }

    fn enum_to_str<T: serde::Serialize>(v: &T) -> String {
        serde_json::to_value(v)
            .ok()
            .and_then(|v| v.as_str().map(|s| s.to_string()))
            .unwrap_or_default()
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_document_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            document_repository_slow_query_threshold(),
        );
        result
    }
}

#[async_trait]
impl DocumentRepository for ScyllaDocumentRepository {
    async fn find_by_id(&self, id: Uuid) -> Result<Option<DocumentEntity>, RepositoryError> {
        self.observe_slow_query("document_repository.scylladb.find_by_id", async move {
            let query = format!("SELECT {} FROM documents WHERE id = ?", SELECT_COLUMNS);

            let result = self
                .session
                .query_unpaged(query.as_str(), (id,))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            if let Some(row) = rows
                .maybe_first_row::<DocumentRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                return Ok(Self::row_to_entity(row));
            }
            Ok(None)
        })
        .await
    }

    async fn find_by_document_id(
        &self,
        document_id: &str,
    ) -> Result<Option<DocumentEntity>, RepositoryError> {
        self.observe_slow_query(
            "document_repository.scylladb.find_by_document_id",
            async move {
                let query = format!(
                    "SELECT {} FROM documents WHERE document_id = ? ALLOW FILTERING",
                    SELECT_COLUMNS
                );

                let result = self
                    .session
                    .query_unpaged(query.as_str(), (document_id,))
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;

                let rows = result
                    .into_rows_result()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;

                for row in rows
                    .rows::<DocumentRow>()
                    .map_err(|e| RepositoryError::Query(e.to_string()))?
                {
                    let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                    if let Some(entity) = Self::row_to_entity(row) {
                        return Ok(Some(entity));
                    }
                }
                Ok(None)
            },
        )
        .await
    }

    async fn find_by_file_id(&self, file_id: Uuid) -> Result<Vec<DocumentEntity>, RepositoryError> {
        self.observe_slow_query("document_repository.scylladb.find_by_file_id", async move {
            let query = format!(
                "SELECT {} FROM documents WHERE file_id = ? ALLOW FILTERING",
                SELECT_COLUMNS
            );

            let result = self
                .session
                .query_unpaged(query.as_str(), (file_id,))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let mut docs = Vec::new();
            for row in rows
                .rows::<DocumentRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                if let Some(entity) = Self::row_to_entity(row) {
                    docs.push(entity);
                }
            }
            Ok(docs)
        })
        .await
    }

    async fn create(&self, doc: NewDocumentEntity) -> Result<DocumentEntity, RepositoryError> {
        self.observe_slow_query("document_repository.scylladb.create", async move {
            let now = Utc::now();
            let doc_type_str = Self::enum_to_str(&doc.doc_type);
            let metadata_str = doc
                .metadata
                .as_ref()
                .map(|m| serde_json::to_string(m).unwrap_or_default());

            let query = format!(
                "INSERT INTO documents ({}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                SELECT_COLUMNS
            );

            self.session
                .query_unpaged(
                    query.as_str(),
                    (
                        doc.id,
                        doc.app_id,
                        &doc.document_id,
                        doc.file_id,
                        &doc.decrypt_key,
                        &doc_type_str,
                        doc.creator_id,
                        &metadata_str,
                        &doc.description,
                        now,
                        now,
                        Option::<DateTime<Utc>>::None,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(DocumentEntity {
                id: doc.id,
                app_id: doc.app_id,
                document_id: doc.document_id,
                file_id: doc.file_id,
                decrypt_key: doc.decrypt_key,
                doc_type: doc.doc_type,
                creator_id: doc.creator_id,
                metadata: doc.metadata,
                description: doc.description,
                created_at: now,
                updated_at: now,
                deleted_at: None,
            })
        })
        .await
    }

    async fn update(
        &self,
        id: Uuid,
        update: UpdateDocumentEntity,
    ) -> Result<DocumentEntity, RepositoryError> {
        self.observe_slow_query("document_repository.scylladb.update", async move {
            let existing = self
                .find_by_id(id)
                .await?
                .ok_or_else(|| RepositoryError::NotFound(format!("Document {} not found", id)))?;

            let now = Utc::now();
            let new_decrypt_key = update.decrypt_key.or(existing.decrypt_key);
            let new_metadata = update.metadata.or(existing.metadata);
            let new_description = update.description.or(existing.description);
            let new_deleted_at = update.deleted_at.or(existing.deleted_at);

            let metadata_str = new_metadata
                .as_ref()
                .map(|m| serde_json::to_string(m).unwrap_or_default());

            let query = "UPDATE documents SET decrypt_key = ?, metadata = ?, description = ?, \
                     deleted_at = ?, updated_at = ? WHERE id = ?";

            self.session
                .query_unpaged(
                    query,
                    (
                        &new_decrypt_key,
                        &metadata_str,
                        &new_description,
                        new_deleted_at,
                        now,
                        id,
                    ),
                )
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(DocumentEntity {
                id: existing.id,
                app_id: existing.app_id,
                document_id: existing.document_id,
                file_id: existing.file_id,
                decrypt_key: new_decrypt_key,
                doc_type: existing.doc_type,
                creator_id: existing.creator_id,
                metadata: new_metadata,
                description: new_description,
                created_at: existing.created_at,
                updated_at: now,
                deleted_at: new_deleted_at,
            })
        })
        .await
    }

    async fn soft_delete(&self, id: Uuid) -> Result<(), RepositoryError> {
        self.observe_slow_query("document_repository.scylladb.soft_delete", async move {
            let now = Utc::now();
            let query = "UPDATE documents SET deleted_at = ?, updated_at = ? WHERE id = ?";

            self.session
                .query_unpaged(query, (now, now, id))
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            Ok(())
        })
        .await
    }

    async fn list(
        &self,
        filter: DocumentFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<DocumentEntity>, RepositoryError> {
        self.observe_slow_query("document_repository.scylladb.list", async move {
            let query = format!("SELECT {} FROM documents ALLOW FILTERING", SELECT_COLUMNS);

            let result = self
                .session
                .query_unpaged(query.as_str(), &[])
                .await
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let rows = result
                .into_rows_result()
                .map_err(|e| RepositoryError::Query(e.to_string()))?;

            let mut items = Vec::new();
            for row in rows
                .rows::<DocumentRow>()
                .map_err(|e| RepositoryError::Query(e.to_string()))?
            {
                let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
                if let Some(entity) = Self::row_to_entity(row) {
                    if Self::matches_filter(&entity, &filter) {
                        items.push(entity);
                    }
                }
            }

            items.sort_by_key(|item| std::cmp::Reverse(item.created_at));
            let total = items.len() as i64;
            let offset = pagination.offset() as usize;
            let paged = if offset < items.len() {
                items
                    .into_iter()
                    .skip(offset)
                    .take(pagination.page_size as usize)
                    .collect()
            } else {
                Vec::new()
            };

            Ok(PagedResult::new(paged, total, &pagination))
        })
        .await
    }

    async fn list_by_creator(
        &self,
        creator_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<DocumentEntity>, RepositoryError> {
        self.observe_slow_query("document_repository.scylladb.list_by_creator", async move {
            self.list(
                DocumentFilter {
                    creator_id: Some(creator_id),
                    ..Default::default()
                },
                pagination,
            )
            .await
        })
        .await
    }
}
