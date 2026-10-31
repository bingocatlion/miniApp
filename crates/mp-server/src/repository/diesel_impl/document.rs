#![allow(dead_code)]

//! Diesel Document Repository 实现

use async_trait::async_trait;
use chrono::Utc;
use diesel::prelude::*;
use uuid::Uuid;

use crate::db::DbPool;
use crate::models::document::{
    DocumentEntity as DieselDocumentEntity, DocumentType as ModelDocumentType,
    NewDocumentEntity as DieselNewDocumentEntity,
    UpdateDocumentEntity as DieselUpdateDocumentEntity,
};
use crate::repository::{
    document_repository_slow_query_threshold, log_document_repository_slow_operation,
    DocumentEntity, DocumentFilter, DocumentRepository, DocumentType, NewDocumentEntity,
    PagedResult, Pagination, RepositoryError, UpdateDocumentEntity,
};
use crate::schema::documents;

/// Diesel 文档 Repository
pub struct DieselDocumentRepository {
    pool: DbPool,
}

impl DieselDocumentRepository {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }

    /// 转换 repository 枚举到 model 枚举
    fn convert_doc_type(t: DocumentType) -> ModelDocumentType {
        match t {
            DocumentType::Image => ModelDocumentType::Image,
            DocumentType::Video => ModelDocumentType::Video,
            DocumentType::Audio => ModelDocumentType::Audio,
            DocumentType::Gif => ModelDocumentType::Gif,
            DocumentType::Pdf => ModelDocumentType::Pdf,
            DocumentType::Word => ModelDocumentType::Word,
            DocumentType::Excel => ModelDocumentType::Excel,
            DocumentType::Powerpoint => ModelDocumentType::Powerpoint,
            DocumentType::Text => ModelDocumentType::Text,
            DocumentType::Archive => ModelDocumentType::Archive,
            DocumentType::Other => ModelDocumentType::Other,
        }
    }

    async fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl std::future::Future<Output = Result<T, RepositoryError>>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op.await;
        log_document_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            document_repository_slow_query_threshold(),
        );
        result
    }
}

#[async_trait]
impl DocumentRepository for DieselDocumentRepository {
    async fn find_by_id(&self, id: Uuid) -> Result<Option<DocumentEntity>, RepositoryError> {
        self.observe_slow_query("document_repository.diesel.find_by_id", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let db_id = crate::db_types::as_db_uuid(id);

                let doc = documents::table
                    .find(db_id)
                    .filter(documents::deleted_at.is_null())
                    .select(DieselDocumentEntity::as_select())
                    .first(&mut conn)
                    .optional()?;

                Ok(doc.map(DocumentEntity::from))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn find_by_document_id(
        &self,
        document_id: &str,
    ) -> Result<Option<DocumentEntity>, RepositoryError> {
        self.observe_slow_query(
            "document_repository.diesel.find_by_document_id",
            async move {
                let pool = self.pool.clone();
                let document_id = document_id.to_string();

                tokio::task::spawn_blocking(move || {
                    let mut conn = pool.get()?;

                    let doc = documents::table
                        .filter(documents::document_id.eq(&document_id))
                        .filter(documents::deleted_at.is_null())
                        .select(DieselDocumentEntity::as_select())
                        .first(&mut conn)
                        .optional()?;

                    Ok(doc.map(DocumentEntity::from))
                })
                .await
                .map_err(|e| RepositoryError::Internal(e.to_string()))?
            },
        )
        .await
    }

    async fn find_by_file_id(&self, file_id: Uuid) -> Result<Vec<DocumentEntity>, RepositoryError> {
        self.observe_slow_query("document_repository.diesel.find_by_file_id", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let db_file_id = crate::db_types::as_db_uuid(file_id);

                let docs: Vec<DieselDocumentEntity> = documents::table
                    .filter(documents::file_id.eq(db_file_id))
                    .filter(documents::deleted_at.is_null())
                    .order(documents::created_at.desc())
                    .select(DieselDocumentEntity::as_select())
                    .load(&mut conn)?;

                Ok(docs.into_iter().map(DocumentEntity::from).collect())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn create(&self, doc: NewDocumentEntity) -> Result<DocumentEntity, RepositoryError> {
        self.observe_slow_query("document_repository.diesel.create", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let created_id = doc.id;

                let new_doc = DieselNewDocumentEntity {
                    id: created_id,
                    app_id: doc.app_id,
                    document_id: doc.document_id,
                    file_id: doc.file_id,
                    decrypt_key: doc.decrypt_key,
                    doc_type: Self::convert_doc_type(doc.doc_type),
                    creator_id: doc.creator_id,
                    metadata: doc.metadata,
                    description: doc.description,
                };

                let created: DieselDocumentEntity = diesel::insert_into(documents::table)
                    .values(new_doc)
                    .returning(DieselDocumentEntity::as_returning())
                    .get_result(&mut conn)?;

                Ok(DocumentEntity::from(created))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn update(
        &self,
        id: Uuid,
        doc: UpdateDocumentEntity,
    ) -> Result<DocumentEntity, RepositoryError> {
        self.observe_slow_query("document_repository.diesel.update", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let db_id = crate::db_types::as_db_uuid(id);

                let update = DieselUpdateDocumentEntity {
                    metadata: doc.metadata,
                    description: doc.description,
                    deleted_at: doc.deleted_at,
                };

                let updated: DieselDocumentEntity = diesel::update(documents::table.find(db_id))
                    .set(update)
                    .returning(DieselDocumentEntity::as_returning())
                    .get_result(&mut conn)?;

                Ok(DocumentEntity::from(updated))
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn soft_delete(&self, id: Uuid) -> Result<(), RepositoryError> {
        self.observe_slow_query("document_repository.diesel.soft_delete", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;
                let db_id = crate::db_types::as_db_uuid(id);

                diesel::update(documents::table.find(db_id))
                    .set(documents::deleted_at.eq(Some(crate::db_types::as_db_time(Utc::now()))))
                    .execute(&mut conn)?;

                Ok(())
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn list(
        &self,
        filter: DocumentFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<DocumentEntity>, RepositoryError> {
        self.observe_slow_query("document_repository.diesel.list", async move {
            let pool = self.pool.clone();

            tokio::task::spawn_blocking(move || {
                let mut conn = pool.get()?;

                let mut query = documents::table
                    .filter(documents::deleted_at.is_null())
                    .into_boxed();

                if let Some(app_id) = filter.app_id {
                    query = query.filter(documents::app_id.eq(app_id));
                }

                if let Some(creator_id) = filter.creator_id {
                    query = query.filter(documents::creator_id.eq(creator_id));
                }

                if let Some(file_id) = filter.file_id {
                    query =
                        query.filter(documents::file_id.eq(crate::db_types::as_db_uuid(file_id)));
                }

                if let Some(doc_type) = filter.doc_type {
                    let dt = match doc_type.as_str() {
                        "image" => ModelDocumentType::Image,
                        "video" => ModelDocumentType::Video,
                        "audio" => ModelDocumentType::Audio,
                        "gif" => ModelDocumentType::Gif,
                        "pdf" => ModelDocumentType::Pdf,
                        "word" => ModelDocumentType::Word,
                        "excel" => ModelDocumentType::Excel,
                        "powerpoint" => ModelDocumentType::Powerpoint,
                        "text" => ModelDocumentType::Text,
                        "archive" => ModelDocumentType::Archive,
                        _ => ModelDocumentType::Other,
                    };
                    query = query.filter(documents::doc_type.eq(dt));
                }

                // Count total
                let mut count_query = documents::table
                    .filter(documents::deleted_at.is_null())
                    .into_boxed();

                if let Some(app_id) = filter.app_id {
                    count_query = count_query.filter(documents::app_id.eq(app_id));
                }
                if let Some(creator_id) = filter.creator_id {
                    count_query = count_query.filter(documents::creator_id.eq(creator_id));
                }
                if let Some(file_id) = filter.file_id {
                    count_query = count_query
                        .filter(documents::file_id.eq(crate::db_types::as_db_uuid(file_id)));
                }

                let total: i64 = count_query.count().get_result(&mut conn)?;

                // Get paginated results
                let offset = (pagination.page.saturating_sub(1)) * pagination.page_size;
                let items: Vec<DieselDocumentEntity> = query
                    .order(documents::created_at.desc())
                    .offset(offset as i64)
                    .limit(pagination.page_size as i64)
                    .select(DieselDocumentEntity::as_select())
                    .load(&mut conn)?;

                Ok(PagedResult {
                    items: items.into_iter().map(DocumentEntity::from).collect(),
                    total,
                    page: pagination.page,
                    page_size: pagination.page_size,
                })
            })
            .await
            .map_err(|e| RepositoryError::Internal(e.to_string()))?
        })
        .await
    }

    async fn list_by_creator(
        &self,
        creator_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<DocumentEntity>, RepositoryError> {
        self.observe_slow_query("document_repository.diesel.list_by_creator", async move {
            self.list(
                DocumentFilter {
                    app_id: None,
                    creator_id: Some(creator_id),
                    file_id: None,
                    doc_type: None,
                },
                pagination,
            )
            .await
        })
        .await
    }
}
