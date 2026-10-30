//! 文件 API 断连/不完整请求回归测试
//!
//! 覆盖客户端上传过程中 HTTP body 提前结束时，文件 API 不应落库或暴露半成品对象。

use std::collections::HashMap;
use std::io::Cursor;
use std::io::Write;
use std::net::{Shutdown, TcpStream};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};
use std::{fs, path::Path};

use actix_web::{
    dev::Service,
    http::{header, StatusCode},
    test, web, App, HttpMessage,
};
use async_trait::async_trait;
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::RwLock;
use uuid::Uuid;

use mp_server::{
    api::file,
    config::{
        AppConfig, BucketConfig, BucketPolicy, FileSystemConfig, LocalStorageConfig,
        StorageModeConfig,
    },
    i18n::I18n,
    middleware::{AuthenticatedUser, SYSTEM_ADMIN_TENANT_ID},
    models::file::{
        generate_file_id, generate_file_id_v5, AttachmentEncryptType, FileContentType,
        FileMediaMetadataDto, FileMediaRelationDto, FileMediaRole, FileVariantType,
    },
    monitoring::SystemMetrics,
    repository::{
        FileEntity, FileFilter, FileRepository, NewFileEntity, PagedResult, Pagination,
        RepositoryError, UpdateFileEntity, UploadStatus,
    },
    services::FileService,
    storage::{
        FileMetadata, LocalStorageBackend, PartInfo, PresignedUrl, RangeDownloadResult,
        StorageBackend, StorageError, StorageResult,
    },
};

const APP_ID: i64 = 9;

#[derive(Default)]
struct CountingFileRepository {
    create_calls: AtomicUsize,
    files: Mutex<HashMap<String, FileEntity>>,
}

/// (bucket, file_id, upload_id) -> part number -> bytes.
type MultipartParts = HashMap<(String, String, String), HashMap<i32, Vec<u8>>>;

#[derive(Default)]
struct PresignedTestStorage {
    objects: Mutex<HashMap<(String, String), Vec<u8>>>,
    multipart: Mutex<MultipartParts>,
}

impl PresignedTestStorage {
    fn put_object(&self, bucket: &str, file_id: &str, data: &[u8]) {
        self.objects
            .lock()
            .expect("storage object mutex should not be poisoned")
            .insert((bucket.to_string(), file_id.to_string()), data.to_vec());
    }
}

#[async_trait]
impl StorageBackend for PresignedTestStorage {
    async fn init(&self) -> Result<(), StorageError> {
        Ok(())
    }

    async fn upload(
        &self,
        bucket: &str,
        file_id: &str,
        data: Vec<u8>,
        _content_type: Option<&str>,
    ) -> Result<StorageResult, StorageError> {
        self.put_object(bucket, file_id, &data);
        Ok(StorageResult {
            path: format!("{bucket}/{file_id}"),
            size: data.len() as u64,
            md5: format!("{:x}", md5::compute(&data)),
            etag: Some(format!("etag-{file_id}")),
        })
    }

    async fn upload_stream(
        &self,
        bucket: &str,
        file_id: &str,
        mut reader: Box<dyn tokio::io::AsyncRead + Send + Unpin>,
        _size: u64,
        content_type: Option<&str>,
    ) -> Result<StorageResult, StorageError> {
        use tokio::io::AsyncReadExt;
        let mut data = Vec::new();
        reader
            .read_to_end(&mut data)
            .await
            .map_err(StorageError::Io)?;
        self.upload(bucket, file_id, data, content_type).await
    }

    async fn download(&self, bucket: &str, file_id: &str) -> Result<Vec<u8>, StorageError> {
        self.objects
            .lock()
            .expect("storage object mutex should not be poisoned")
            .get(&(bucket.to_string(), file_id.to_string()))
            .cloned()
            .ok_or_else(|| StorageError::NotFound(file_id.to_string()))
    }

    async fn download_stream(
        &self,
        bucket: &str,
        file_id: &str,
    ) -> Result<Box<dyn tokio::io::AsyncRead + Send + Unpin>, StorageError> {
        Ok(Box::new(Cursor::new(self.download(bucket, file_id).await?)))
    }

    async fn download_range(
        &self,
        bucket: &str,
        file_id: &str,
        start: u64,
        end: Option<u64>,
    ) -> Result<RangeDownloadResult, StorageError> {
        let data = self.download(bucket, file_id).await?;
        let total_size = data.len() as u64;
        let end = end
            .unwrap_or(total_size.saturating_sub(1))
            .min(total_size.saturating_sub(1));
        let slice = if start <= end && start < total_size {
            data[start as usize..=end as usize].to_vec()
        } else {
            Vec::new()
        };
        Ok(RangeDownloadResult {
            stream: Box::new(Cursor::new(slice)),
            content_length: end.saturating_sub(start).saturating_add(1),
            start,
            end,
            total_size,
        })
    }

    async fn delete(&self, bucket: &str, file_id: &str) -> Result<(), StorageError> {
        self.objects
            .lock()
            .expect("storage object mutex should not be poisoned")
            .remove(&(bucket.to_string(), file_id.to_string()));
        Ok(())
    }

    async fn exists(&self, bucket: &str, file_id: &str) -> Result<bool, StorageError> {
        Ok(self
            .objects
            .lock()
            .expect("storage object mutex should not be poisoned")
            .contains_key(&(bucket.to_string(), file_id.to_string())))
    }

    async fn get_size(&self, bucket: &str, file_id: &str) -> Result<u64, StorageError> {
        Ok(self.download(bucket, file_id).await?.len() as u64)
    }

    async fn get_metadata(
        &self,
        bucket: &str,
        file_id: &str,
    ) -> Result<FileMetadata, StorageError> {
        Ok(FileMetadata {
            size: self.get_size(bucket, file_id).await?,
            content_type: None,
            last_modified: None,
            etag: Some(format!("etag-{file_id}")),
            custom: HashMap::new(),
        })
    }

    async fn init_multipart(
        &self,
        bucket: &str,
        file_id: &str,
        _content_type: Option<&str>,
    ) -> Result<String, StorageError> {
        let upload_id = format!("upload-{file_id}");
        self.multipart
            .lock()
            .expect("storage multipart mutex should not be poisoned")
            .insert(
                (bucket.to_string(), file_id.to_string(), upload_id.clone()),
                HashMap::new(),
            );
        Ok(upload_id)
    }

    async fn upload_part(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
        part_number: i32,
        data: Vec<u8>,
    ) -> Result<PartInfo, StorageError> {
        let mut multipart = self
            .multipart
            .lock()
            .expect("storage multipart mutex should not be poisoned");
        let parts = multipart
            .get_mut(&(
                bucket.to_string(),
                file_id.to_string(),
                upload_id.to_string(),
            ))
            .ok_or_else(|| StorageError::NotFound(upload_id.to_string()))?;
        parts.insert(part_number, data.clone());
        Ok(PartInfo {
            part_number,
            etag: format!("etag-{part_number}"),
            size: data.len() as u64,
        })
    }

    async fn complete_multipart(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
        _parts: Vec<PartInfo>,
    ) -> Result<StorageResult, StorageError> {
        let mut multipart = self
            .multipart
            .lock()
            .expect("storage multipart mutex should not be poisoned");
        let mut parts = multipart
            .remove(&(
                bucket.to_string(),
                file_id.to_string(),
                upload_id.to_string(),
            ))
            .ok_or_else(|| StorageError::NotFound(upload_id.to_string()))?
            .into_iter()
            .collect::<Vec<_>>();
        parts.sort_by_key(|(part_number, _)| *part_number);
        let mut data = Vec::new();
        for (_, part_data) in parts {
            data.extend_from_slice(&part_data);
        }
        self.put_object(bucket, file_id, &data);
        Ok(StorageResult {
            path: format!("{bucket}/{file_id}"),
            size: data.len() as u64,
            md5: format!("{:x}", md5::compute(&data)),
            etag: Some(format!("etag-{file_id}")),
        })
    }

    async fn abort_multipart(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
    ) -> Result<(), StorageError> {
        self.multipart
            .lock()
            .expect("storage multipart mutex should not be poisoned")
            .remove(&(
                bucket.to_string(),
                file_id.to_string(),
                upload_id.to_string(),
            ));
        Ok(())
    }

    async fn list_parts(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
    ) -> Result<Vec<PartInfo>, StorageError> {
        let mut parts = self
            .multipart
            .lock()
            .expect("storage multipart mutex should not be poisoned")
            .get(&(
                bucket.to_string(),
                file_id.to_string(),
                upload_id.to_string(),
            ))
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|(part_number, data)| PartInfo {
                part_number,
                etag: format!("etag-{part_number}"),
                size: data.len() as u64,
            })
            .collect::<Vec<_>>();
        parts.sort_by_key(|part| part.part_number);
        Ok(parts)
    }

    async fn generate_presigned_upload_url(
        &self,
        bucket: &str,
        file_id: &str,
        expires_in: u64,
    ) -> Result<PresignedUrl, StorageError> {
        Ok(PresignedUrl {
            url: format!("https://storage.test/{bucket}/{file_id}?expires={expires_in}"),
            expires_at: chrono::Utc::now().timestamp() + expires_in as i64,
            method: "PUT".to_string(),
        })
    }

    async fn generate_presigned_download_url(
        &self,
        bucket: &str,
        file_id: &str,
        expires_in: u64,
    ) -> Result<PresignedUrl, StorageError> {
        Ok(PresignedUrl {
            url: format!("https://storage.test/{bucket}/{file_id}?download=1&expires={expires_in}"),
            expires_at: chrono::Utc::now().timestamp() + expires_in as i64,
            method: "GET".to_string(),
        })
    }

    async fn generate_presigned_part_url(
        &self,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
        part_number: i32,
        expires_in: u64,
    ) -> Result<PresignedUrl, StorageError> {
        Ok(PresignedUrl {
            url: format!(
                "https://storage.test/{bucket}/{file_id}?upload_id={upload_id}&part={part_number}&expires={expires_in}"
            ),
            expires_at: chrono::Utc::now().timestamp() + expires_in as i64,
            method: "PUT".to_string(),
        })
    }
}

impl CountingFileRepository {
    fn create_count(&self) -> usize {
        self.create_calls.load(Ordering::SeqCst)
    }

    fn file(&self, file_id: &str) -> Option<FileEntity> {
        self.files
            .lock()
            .expect("repository mutex should not be poisoned")
            .get(file_id)
            .cloned()
    }
}

#[async_trait]
impl FileRepository for CountingFileRepository {
    async fn find_by_id(&self, _id: Uuid) -> Result<Option<FileEntity>, RepositoryError> {
        Ok(self
            .files
            .lock()
            .expect("repository mutex should not be poisoned")
            .values()
            .find(|file| file.id == _id)
            .cloned())
    }

    async fn find_by_file_id(&self, file_id: &str) -> Result<Option<FileEntity>, RepositoryError> {
        Ok(self.file(file_id))
    }

    async fn find_by_md5(
        &self,
        _app_id: i64,
        _bucket: &str,
        _md5: &str,
    ) -> Result<Option<FileEntity>, RepositoryError> {
        Ok(None)
    }

    async fn create(&self, file: NewFileEntity) -> Result<FileEntity, RepositoryError> {
        self.create_calls.fetch_add(1, Ordering::SeqCst);
        let entity = file_entity_from_new(file);
        self.files
            .lock()
            .expect("repository mutex should not be poisoned")
            .insert(entity.file_id.clone(), entity.clone());
        Ok(entity)
    }

    async fn update(
        &self,
        id: Uuid,
        update: UpdateFileEntity,
    ) -> Result<FileEntity, RepositoryError> {
        let mut files = self
            .files
            .lock()
            .expect("repository mutex should not be poisoned");
        let file = files
            .values_mut()
            .find(|file| file.id == id)
            .ok_or_else(|| RepositoryError::NotFound("file not found".to_string()))?;

        if let Some(storage_path) = update.storage_path {
            file.storage_path = storage_path;
        }
        if let Some(uploaded_parts) = update.uploaded_parts {
            file.uploaded_parts = Some(uploaded_parts);
        }
        if let Some(upload_status) = update.upload_status {
            file.upload_status = upload_status;
        }
        if let Some(completed_at) = update.completed_at {
            file.completed_at = Some(completed_at);
        }
        if let Some(deleted_at) = update.deleted_at {
            file.deleted_at = Some(deleted_at);
        }
        file.updated_at = chrono::Utc::now();

        Ok(file.clone())
    }

    async fn update_uploaded_parts(&self, id: Uuid, count: i32) -> Result<(), RepositoryError> {
        let mut files = self
            .files
            .lock()
            .expect("repository mutex should not be poisoned");
        let file = files
            .values_mut()
            .find(|file| file.id == id)
            .ok_or_else(|| RepositoryError::NotFound("file not found".to_string()))?;
        file.uploaded_parts = Some(count);
        file.updated_at = chrono::Utc::now();
        Ok(())
    }

    async fn soft_delete(&self, _id: Uuid) -> Result<(), RepositoryError> {
        Ok(())
    }

    async fn list(
        &self,
        _filter: FileFilter,
        pagination: Pagination,
    ) -> Result<PagedResult<FileEntity>, RepositoryError> {
        Ok(PagedResult::new(Vec::new(), 0, &pagination))
    }

    async fn list_by_uploader(
        &self,
        _uploader_id: i64,
        pagination: Pagination,
    ) -> Result<PagedResult<FileEntity>, RepositoryError> {
        Ok(PagedResult::new(Vec::new(), 0, &pagination))
    }
}

fn file_entity_from_new(file: NewFileEntity) -> FileEntity {
    let now = chrono::Utc::now();
    FileEntity {
        id: file.id,
        app_id: file.app_id,
        uploader_id: file.uploader_id,
        file_id: file.file_id,
        original_name: file.original_name,
        file_size: file.file_size,
        md5_hash: file.md5_hash,
        mime_type: file.mime_type,
        encrypt_type: file.encrypt_type,
        content_type: file.content_type,
        storage_mode: file.storage_mode,
        bucket: file.bucket,
        storage_path: file.storage_path,
        is_multipart: file.is_multipart,
        multipart_upload_id: file.multipart_upload_id,
        total_parts: file.total_parts,
        uploaded_parts: file.uploaded_parts,
        upload_status: file.upload_status,
        created_at: now,
        updated_at: now,
        completed_at: None,
        deleted_at: None,
        encryption_key: file.encryption_key,
        media_role: file.media_role,
        relation_flags: file.relation_flags,
        variant_type: file.variant_type,
        variant_param_hash: file.variant_param_hash,
        source_uuid: file.source_uuid,
        source_file_id: file.source_file_id,
        cover_file_id: file.cover_file_id,
        cover_params_json: file.cover_params_json,
        media_metadata_json: file.media_metadata_json,
        processing_status: file.processing_status,
        processing_error_json: file.processing_error_json,
    }
}

fn test_i18n() -> web::Data<I18n> {
    let locales_dir = format!("{}/locales", env!("CARGO_MANIFEST_DIR"));
    web::Data::new(I18n::new(&locales_dir).expect("i18n should load locale files"))
}

fn collect_files(path: &Path, files: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(path).expect("read storage directory") {
        let entry = entry.expect("read storage entry");
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, files);
        } else if path.is_file() {
            files.push(path);
        }
    }
}

fn test_filesystem_config(temp_dir: &TempDir) -> FileSystemConfig {
    FileSystemConfig {
        storage_mode: StorageModeConfig::Local,
        local: LocalStorageConfig {
            base_path: temp_dir.path().to_string_lossy().to_string(),
            buckets: vec![BucketConfig {
                name: "public".to_string(),
                policy: BucketPolicy::Public,
            }],
        },
        ..FileSystemConfig::default()
    }
}

fn test_direct_s3_filesystem_config() -> FileSystemConfig {
    let mut config = FileSystemConfig {
        storage_mode: StorageModeConfig::DirectS3,
        ..FileSystemConfig::default()
    };
    config.s3.buckets = vec![BucketConfig {
        name: "public".to_string(),
        policy: BucketPolicy::Public,
    }];
    config
}

fn partial_upload_body(boundary: &str, client_file_id: &str) -> String {
    format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"bucket\"\r\n\r\n\
         public\r\n\
         --{boundary}\r\n\
         Content-Disposition: form-data; name=\"client_file_id\"\r\n\r\n\
         {client_file_id}\r\n\
         --{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"broken.txt\"\r\n\
         Content-Type: text/plain\r\n\r\n\
         partial payload without closing boundary"
    )
}

fn multipart_part_body(
    boundary: &str,
    file_id: &str,
    upload_id: &str,
    part_number: i32,
    data: &[u8],
) -> Vec<u8> {
    let mut body = Vec::new();
    multipart_text_field(&mut body, boundary, "file_id", file_id);
    multipart_text_field(&mut body, boundary, "upload_id", upload_id);
    multipart_text_field(&mut body, boundary, "part_number", &part_number.to_string());
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        b"Content-Disposition: form-data; name=\"file\"; filename=\"part.bin\"\r\n",
    );
    body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
    body.extend_from_slice(data);
    body.extend_from_slice(b"\r\n");
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

fn complete_upload_body(
    boundary: &str,
    client_file_id: &str,
    filename: &str,
    data: &[u8],
) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Disposition: form-data; name=\"bucket\"\r\n\r\n");
    body.extend_from_slice(b"public\r\n");

    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Disposition: form-data; name=\"client_file_id\"\r\n\r\n");
    body.extend_from_slice(client_file_id.as_bytes());
    body.extend_from_slice(b"\r\n");

    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Disposition: form-data; name=\"md5\"\r\n\r\n");
    body.extend_from_slice(format!("{:x}", md5::compute(data)).as_bytes());
    body.extend_from_slice(b"\r\n");

    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Disposition: form-data; name=\"file\"; filename=\"");
    body.extend_from_slice(filename.as_bytes());
    body.extend_from_slice(b"\"\r\nContent-Type: text/plain\r\n\r\n");
    body.extend_from_slice(data);
    body.extend_from_slice(b"\r\n");
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

fn multipart_text_field(body: &mut Vec<u8>, boundary: &str, name: &str, value: &str) {
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
    );
    body.extend_from_slice(value.as_bytes());
    body.extend_from_slice(b"\r\n");
}

fn assert_metric_line(metrics: &str, line: &str) {
    assert!(
        metrics.lines().any(|actual| actual.trim() == line),
        "expected metrics line `{line}` in:\n{metrics}"
    );
}

async fn assert_status_ok(response: actix_web::dev::ServiceResponse, context: &str) -> web::Bytes {
    let status = response.status();
    let body = test::read_body(response).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{context} failed with body: {}",
        String::from_utf8_lossy(&body)
    );
    body
}

fn complete_upload_body_with_fields(
    boundary: &str,
    client_file_id: &str,
    filename: &str,
    content_type: FileContentType,
    data: &[u8],
    extra_fields: &[(&str, String)],
) -> Vec<u8> {
    let mut body = Vec::new();
    multipart_text_field(&mut body, boundary, "bucket", "public");
    multipart_text_field(&mut body, boundary, "client_file_id", client_file_id);
    multipart_text_field(
        &mut body,
        boundary,
        "content_type",
        &content_type.as_u8().to_string(),
    );
    multipart_text_field(
        &mut body,
        boundary,
        "md5",
        &format!("{:x}", md5::compute(data)),
    );
    for (name, value) in extra_fields {
        multipart_text_field(&mut body, boundary, name, value);
    }

    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Disposition: form-data; name=\"file\"; filename=\"");
    body.extend_from_slice(filename.as_bytes());
    body.extend_from_slice(b"\"\r\nContent-Type: application/octet-stream\r\n\r\n");
    body.extend_from_slice(data);
    body.extend_from_slice(b"\r\n");
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

fn partial_part_upload_body(boundary: &str, file_id: &str, upload_id: &str) -> String {
    format!(
        "--{boundary}\r\n\
         Content-Disposition: form-data; name=\"file_id\"\r\n\r\n\
         {file_id}\r\n\
         --{boundary}\r\n\
         Content-Disposition: form-data; name=\"upload_id\"\r\n\r\n\
         {upload_id}\r\n\
         --{boundary}\r\n\
         Content-Disposition: form-data; name=\"part_number\"\r\n\r\n\
         1\r\n\
         --{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"part-1.bin\"\r\n\
         Content-Type: application/octet-stream\r\n\r\n\
         partial part payload without closing boundary"
    )
}

#[actix_web::test]
async fn complete_single_upload_then_download_roundtrips_through_file_api() {
    let temp_dir = TempDir::new().expect("temp dir");
    let fs_config = test_filesystem_config(&temp_dir);
    let storage: Arc<dyn StorageBackend> =
        Arc::new(LocalStorageBackend::new(fs_config.local.clone()));
    storage.init().await.expect("storage init");

    let repository = Arc::new(CountingFileRepository::default());
    let file_service = Arc::new(RwLock::new(FileService::new(
        storage,
        fs_config.clone(),
        repository.clone(),
        None,
    )));

    let tenant_id = Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid tenant uuid");
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(AppConfig::default()))
            .app_data(test_i18n())
            .app_data(web::Data::new(file_service))
            .wrap_fn(move |req, srv| {
                req.extensions_mut().insert(AuthenticatedUser {
                    user_id: 1001,
                    tenant_id,
                });
                srv.call(req)
            })
            .configure(file::configure),
    )
    .await;

    let boundary = "mp-complete-boundary";
    let filename = "roundtrip.txt";
    let file_bytes = b"complete upload then download through file api".to_vec();
    let client_file_id = generate_file_id(
        APP_ID,
        1001,
        AttachmentEncryptType::None,
        FileContentType::Text,
        "public",
    );
    let body = complete_upload_body(boundary, &client_file_id, filename, &file_bytes);

    let upload_request = test::TestRequest::post()
        .uri("/api/v1/files/upload")
        .insert_header((
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        ))
        .insert_header(("X-App-Id", APP_ID.to_string()))
        .set_payload(body)
        .to_request();

    let upload_response = test::call_service(&app, upload_request).await;
    assert_eq!(upload_response.status(), StatusCode::OK);
    let upload_body = test::read_body(upload_response).await;
    let upload_json: serde_json::Value =
        serde_json::from_slice(&upload_body).expect("upload response should be JSON");
    let file_id = upload_json["data"]["file_id"]
        .as_str()
        .expect("upload response should include file_id")
        .to_string();
    assert_eq!(file_id, client_file_id);

    let stored_file = repository
        .file(&file_id)
        .expect("successful upload should create file record");
    assert_eq!(repository.create_count(), 1);
    assert_eq!(stored_file.upload_status, UploadStatus::Completed);
    assert_eq!(stored_file.file_size, file_bytes.len() as i64);
    assert_eq!(stored_file.original_name, filename);

    let mut storage_files = Vec::new();
    collect_files(temp_dir.path(), &mut storage_files);
    assert!(
        !storage_files.is_empty(),
        "successful upload should create a storage object"
    );

    let download_request = test::TestRequest::get()
        .uri(&format!("/api/v1/file-download/{file_id}?bucket=public"))
        .to_request();
    let download_response = test::call_service(&app, download_request).await;
    assert_eq!(download_response.status(), StatusCode::OK);
    let downloaded = test::read_body(download_response).await;
    assert_eq!(downloaded.as_ref(), file_bytes.as_slice());
}

#[actix_web::test]
async fn http_upload_persists_v5_media_metadata_and_relation() {
    let temp_dir = TempDir::new().expect("temp dir");
    let fs_config = test_filesystem_config(&temp_dir);
    let storage: Arc<dyn StorageBackend> =
        Arc::new(LocalStorageBackend::new(fs_config.local.clone()));
    storage.init().await.expect("storage init");

    let repository = Arc::new(CountingFileRepository::default());
    let file_service = Arc::new(RwLock::new(FileService::new(
        storage,
        fs_config.clone(),
        repository.clone(),
        None,
    )));

    let tenant_id = Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid tenant uuid");
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(AppConfig::default()))
            .app_data(test_i18n())
            .app_data(web::Data::new(file_service))
            .wrap_fn(move |req, srv| {
                req.extensions_mut().insert(AuthenticatedUser {
                    user_id: 1001,
                    tenant_id,
                });
                srv.call(req)
            })
            .configure(file::configure),
    )
    .await;

    let source_uuid = Uuid::parse_str("018f6d0a-8d5f-7b7a-9a1e-8c9a7f000101").unwrap();
    let client_file_id = generate_file_id_v5(
        APP_ID,
        1001,
        AttachmentEncryptType::None,
        FileContentType::Video,
        "public",
        FileMediaRole::Original,
        0,
        FileVariantType::Original,
        0,
        source_uuid,
    );
    let media_metadata = FileMediaMetadataDto {
        duration_ms: Some(42_000),
        width: Some(1280),
        height: Some(720),
        bitrate: Some(800_000),
        frame_rate: Some(30.0),
        video_codec: Some("h264".to_string()),
        audio_codec: Some("aac".to_string()),
        container: Some("mp4".to_string()),
        rotation_degrees: Some(0),
    };
    let media_relation = FileMediaRelationDto {
        media_role: Some(FileMediaRole::Original),
        relation_flags: Some(0),
        variant_type: Some(FileVariantType::Original),
        variant_param_hash: Some(0),
        source_uuid: Some(source_uuid.to_string()),
        source_file_id: None,
        cover_file_id: None,
        cover_params_json: None,
    };
    let body = complete_upload_body_with_fields(
        "mp-media-boundary",
        &client_file_id,
        "clip.mp4",
        FileContentType::Video,
        b"video bytes",
        &[
            (
                "media_metadata",
                serde_json::to_string(&media_metadata).expect("metadata json"),
            ),
            (
                "media_relation",
                serde_json::to_string(&media_relation).expect("relation json"),
            ),
        ],
    );

    let request = test::TestRequest::post()
        .uri("/api/v1/files/upload")
        .insert_header((
            header::CONTENT_TYPE,
            "multipart/form-data; boundary=mp-media-boundary",
        ))
        .insert_header(("X-App-Id", APP_ID.to_string()))
        .set_payload(body)
        .to_request();
    let response = test::call_service(&app, request).await;
    let status = response.status();
    let response_body = test::read_body(response).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "unexpected upload response: {}",
        String::from_utf8_lossy(&response_body)
    );

    let stored = repository
        .file(&client_file_id)
        .expect("HTTP upload should create file record");
    assert_eq!(
        stored.content_type,
        mp_server::repository::FileContentType::Video
    );
    assert_eq!(stored.media_role.as_deref(), Some("original"));
    assert_eq!(stored.variant_type.as_deref(), Some("original"));
    assert_eq!(stored.relation_flags, Some(0));
    assert_eq!(
        stored.source_uuid.as_deref(),
        Some(source_uuid.to_string().as_str())
    );
    assert!(stored
        .media_metadata_json
        .as_deref()
        .unwrap_or_default()
        .contains("\"duration_ms\":42000"));
}

#[actix_web::test]
async fn http_cover_then_video_upload_returns_relation_from_info_endpoint() {
    let temp_dir = TempDir::new().expect("temp dir");
    let fs_config = test_filesystem_config(&temp_dir);
    let storage: Arc<dyn StorageBackend> =
        Arc::new(LocalStorageBackend::new(fs_config.local.clone()));
    storage.init().await.expect("storage init");

    let repository = Arc::new(CountingFileRepository::default());
    let file_service = Arc::new(RwLock::new(FileService::new(
        storage,
        fs_config.clone(),
        repository.clone(),
        None,
    )));

    let tenant_id = Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid tenant uuid");
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(AppConfig::default()))
            .app_data(test_i18n())
            .app_data(web::Data::new(file_service))
            .wrap_fn(move |req, srv| {
                req.extensions_mut().insert(AuthenticatedUser {
                    user_id: 1001,
                    tenant_id,
                });
                srv.call(req)
            })
            .configure(file::configure),
    )
    .await;

    let source_uuid = Uuid::parse_str("018f6d0a-8d5f-7b7a-9a1e-8c9a7f000103").unwrap();
    let cover_file_id = generate_file_id_v5(
        APP_ID,
        1001,
        AttachmentEncryptType::None,
        FileContentType::Image,
        "public",
        FileMediaRole::Cover,
        0,
        FileVariantType::VideoCover,
        80,
        source_uuid,
    );
    let cover_relation = FileMediaRelationDto {
        media_role: Some(FileMediaRole::Cover),
        relation_flags: Some(0),
        variant_type: Some(FileVariantType::VideoCover),
        variant_param_hash: Some(80),
        source_uuid: Some(source_uuid.to_string()),
        source_file_id: None,
        cover_file_id: None,
        cover_params_json: Some(r#"{"quality":80,"time_ms":0}"#.to_string()),
    };
    let cover_body = complete_upload_body_with_fields(
        "mp-cover-boundary",
        &cover_file_id,
        "cover.jpg",
        FileContentType::Image,
        b"cover image bytes",
        &[(
            "media_relation",
            serde_json::to_string(&cover_relation).expect("cover relation json"),
        )],
    );
    let cover_request = test::TestRequest::post()
        .uri("/api/v1/files/upload")
        .insert_header((
            header::CONTENT_TYPE,
            "multipart/form-data; boundary=mp-cover-boundary",
        ))
        .insert_header(("X-App-Id", APP_ID.to_string()))
        .set_payload(cover_body)
        .to_request();
    let cover_response = test::call_service(&app, cover_request).await;
    let cover_status = cover_response.status();
    let cover_response_body = test::read_body(cover_response).await;
    assert_eq!(
        cover_status,
        StatusCode::OK,
        "unexpected cover upload response: {}",
        String::from_utf8_lossy(&cover_response_body)
    );

    let video_file_id = generate_file_id_v5(
        APP_ID,
        1001,
        AttachmentEncryptType::None,
        FileContentType::Video,
        "public",
        FileMediaRole::Original,
        1,
        FileVariantType::Original,
        0,
        source_uuid,
    );
    let video_metadata = FileMediaMetadataDto {
        duration_ms: Some(7_000),
        width: Some(640),
        height: Some(360),
        bitrate: Some(512_000),
        frame_rate: Some(24.0),
        video_codec: Some("h264".to_string()),
        audio_codec: None,
        container: Some("mp4".to_string()),
        rotation_degrees: Some(0),
    };
    let video_relation = FileMediaRelationDto {
        media_role: Some(FileMediaRole::Original),
        relation_flags: Some(1),
        variant_type: Some(FileVariantType::Original),
        variant_param_hash: Some(0),
        source_uuid: Some(source_uuid.to_string()),
        source_file_id: None,
        cover_file_id: Some(cover_file_id.clone()),
        cover_params_json: Some(r#"{"quality":80,"time_ms":0}"#.to_string()),
    };
    let video_body = complete_upload_body_with_fields(
        "mp-video-boundary",
        &video_file_id,
        "clip.mp4",
        FileContentType::Video,
        b"video bytes",
        &[
            (
                "media_metadata",
                serde_json::to_string(&video_metadata).expect("video metadata json"),
            ),
            (
                "media_relation",
                serde_json::to_string(&video_relation).expect("video relation json"),
            ),
        ],
    );
    let video_request = test::TestRequest::post()
        .uri("/api/v1/files/upload")
        .insert_header((
            header::CONTENT_TYPE,
            "multipart/form-data; boundary=mp-video-boundary",
        ))
        .insert_header(("X-App-Id", APP_ID.to_string()))
        .set_payload(video_body)
        .to_request();
    let video_response = test::call_service(&app, video_request).await;
    let video_status = video_response.status();
    let video_response_body = test::read_body(video_response).await;
    assert_eq!(
        video_status,
        StatusCode::OK,
        "unexpected video upload response: {}",
        String::from_utf8_lossy(&video_response_body)
    );

    let stored_video = repository
        .file(&video_file_id)
        .expect("video upload should create file record");
    assert_eq!(
        stored_video.cover_file_id.as_deref(),
        Some(cover_file_id.as_str())
    );
    assert_eq!(stored_video.relation_flags, Some(1));

    let info_request = test::TestRequest::get()
        .uri(&format!("/api/v1/files/{video_file_id}/info"))
        .to_request();
    let info_response = test::call_service(&app, info_request).await;
    assert_eq!(info_response.status(), StatusCode::OK);
    let info_body = test::read_body(info_response).await;
    let info_json: serde_json::Value =
        serde_json::from_slice(&info_body).expect("info response should be JSON");
    assert_eq!(info_json["data"]["file_id"], video_file_id);
    assert_eq!(info_json["data"]["media_metadata"]["duration_ms"], 7_000);
    assert_eq!(
        info_json["data"]["media_relation"]["cover_file_id"],
        cover_file_id
    );
    assert_eq!(info_json["data"]["media_relation"]["relation_flags"], 1);
}

#[actix_web::test]
async fn http_video_upload_missing_cover_returns_400_without_storage_side_effects() {
    let temp_dir = TempDir::new().expect("temp dir");
    let fs_config = test_filesystem_config(&temp_dir);
    let storage: Arc<dyn StorageBackend> =
        Arc::new(LocalStorageBackend::new(fs_config.local.clone()));
    storage.init().await.expect("storage init");

    let repository = Arc::new(CountingFileRepository::default());
    let file_service = Arc::new(RwLock::new(FileService::new(
        storage,
        fs_config.clone(),
        repository.clone(),
        None,
    )));

    let tenant_id = Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid tenant uuid");
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(AppConfig::default()))
            .app_data(test_i18n())
            .app_data(web::Data::new(file_service))
            .wrap_fn(move |req, srv| {
                req.extensions_mut().insert(AuthenticatedUser {
                    user_id: 1001,
                    tenant_id,
                });
                srv.call(req)
            })
            .configure(file::configure),
    )
    .await;

    let source_uuid = Uuid::parse_str("018f6d0a-8d5f-7b7a-9a1e-8c9a7f000102").unwrap();
    let client_file_id = generate_file_id_v5(
        APP_ID,
        1001,
        AttachmentEncryptType::None,
        FileContentType::Video,
        "public",
        FileMediaRole::Original,
        1,
        FileVariantType::Original,
        0,
        source_uuid,
    );
    let media_relation = FileMediaRelationDto {
        media_role: Some(FileMediaRole::Original),
        relation_flags: Some(1),
        variant_type: Some(FileVariantType::Original),
        variant_param_hash: Some(0),
        source_uuid: Some(source_uuid.to_string()),
        source_file_id: None,
        cover_file_id: Some("missing-cover-id".to_string()),
        cover_params_json: None,
    };
    let body = complete_upload_body_with_fields(
        "mp-missing-cover-boundary",
        &client_file_id,
        "clip.mp4",
        FileContentType::Video,
        b"video bytes should not be stored",
        &[(
            "media_relation",
            serde_json::to_string(&media_relation).expect("relation json"),
        )],
    );

    let request = test::TestRequest::post()
        .uri("/api/v1/files/upload")
        .insert_header((
            header::CONTENT_TYPE,
            "multipart/form-data; boundary=mp-missing-cover-boundary",
        ))
        .insert_header(("X-App-Id", APP_ID.to_string()))
        .set_payload(body)
        .to_request();
    let response = test::call_service(&app, request).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = test::read_body(response).await;
    let json: serde_json::Value = serde_json::from_slice(&body).expect("error json");
    assert!(
        json["message"]
            .as_str()
            .unwrap_or_default()
            .contains("media_cover_not_found"),
        "unexpected missing-cover error response: {}",
        String::from_utf8_lossy(&body)
    );
    assert_eq!(repository.create_count(), 0);

    let mut uploaded_files = Vec::new();
    collect_files(temp_dir.path(), &mut uploaded_files);
    assert!(
        uploaded_files.is_empty(),
        "missing-cover upload should not create storage objects: {:?}",
        uploaded_files
    );
}

#[actix_web::test]
async fn http_download_missing_file_returns_404_error_json() {
    let temp_dir = TempDir::new().expect("temp dir");
    let fs_config = test_filesystem_config(&temp_dir);
    let storage: Arc<dyn StorageBackend> =
        Arc::new(LocalStorageBackend::new(fs_config.local.clone()));
    storage.init().await.expect("storage init");

    let repository = Arc::new(CountingFileRepository::default());
    let file_service = Arc::new(RwLock::new(FileService::new(
        storage, fs_config, repository, None,
    )));

    let tenant_id = Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid tenant uuid");
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(AppConfig::default()))
            .app_data(test_i18n())
            .app_data(web::Data::new(file_service))
            .wrap_fn(move |req, srv| {
                req.extensions_mut().insert(AuthenticatedUser {
                    user_id: 1001,
                    tenant_id,
                });
                srv.call(req)
            })
            .configure(file::configure),
    )
    .await;

    let request = test::TestRequest::get()
        .uri("/api/v1/file-download/missing-file-id?bucket=public")
        .to_request();
    let response = test::call_service(&app, request).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = test::read_body(response).await;
    let json: serde_json::Value = serde_json::from_slice(&body).expect("error json");
    assert_ne!(
        json.get("code"),
        Some(&serde_json::Value::Number(0.into())),
        "404 response should not be encoded as a successful empty file"
    );
}

#[actix_web::test]
async fn file_http_handlers_increment_runtime_metrics_for_upload_download_multipart_presigned_and_confirm(
) {
    let fs_config = test_direct_s3_filesystem_config();
    let storage = Arc::new(PresignedTestStorage::default());
    let repository = Arc::new(CountingFileRepository::default());
    let file_service = Arc::new(RwLock::new(FileService::new(
        storage.clone(),
        fs_config,
        repository.clone(),
        None,
    )));
    let system_metrics = SystemMetrics::default();

    let tenant_id = Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid tenant uuid");
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(AppConfig::default()))
            .app_data(test_i18n())
            .app_data(web::Data::new(file_service))
            .app_data(web::Data::new(system_metrics))
            .wrap_fn(move |req, srv| {
                req.extensions_mut().insert(AuthenticatedUser {
                    user_id: 1001,
                    tenant_id,
                });
                srv.call(req)
            })
            .configure(file::configure)
            .configure(mp_server::monitoring::configure),
    )
    .await;

    let single_file_bytes = b"runtime metrics upload download payload".to_vec();
    let single_file_id = generate_file_id(
        APP_ID,
        1001,
        AttachmentEncryptType::None,
        FileContentType::Text,
        "public",
    );
    let upload_body = complete_upload_body(
        "mp-runtime-upload-boundary",
        &single_file_id,
        "runtime.txt",
        &single_file_bytes,
    );
    let upload_request = test::TestRequest::post()
        .uri("/api/v1/files/upload")
        .insert_header((
            header::CONTENT_TYPE,
            "multipart/form-data; boundary=mp-runtime-upload-boundary",
        ))
        .insert_header(("X-App-Id", APP_ID.to_string()))
        .set_payload(upload_body)
        .to_request();
    let upload_response = test::call_service(&app, upload_request).await;
    assert_status_ok(upload_response, "single upload").await;

    let download_request = test::TestRequest::get()
        .uri(&format!(
            "/api/v1/file-download/{single_file_id}?bucket=public"
        ))
        .to_request();
    let download_response = test::call_service(&app, download_request).await;
    let downloaded = assert_status_ok(download_response, "single download").await;
    assert_eq!(downloaded.as_ref(), single_file_bytes.as_slice());

    let missing_download_request = test::TestRequest::get()
        .uri("/api/v1/file-download/missing-runtime-file?bucket=public")
        .to_request();
    let missing_download_response = test::call_service(&app, missing_download_request).await;
    assert_eq!(missing_download_response.status(), StatusCode::NOT_FOUND);

    let multipart_file_id = generate_file_id(
        APP_ID,
        1001,
        AttachmentEncryptType::None,
        FileContentType::Text,
        "public",
    );
    let multipart_init_request = test::TestRequest::post()
        .uri("/api/v1/files/multipart/init")
        .insert_header(("X-App-Id", APP_ID.to_string()))
        .set_json(json!({
            "bucket": "public",
            "filename": "multipart.txt",
            "client_file_id": multipart_file_id,
            "size": 12
        }))
        .to_request();
    let multipart_init_response = test::call_service(&app, multipart_init_request).await;
    let multipart_init_body = assert_status_ok(multipart_init_response, "multipart init").await;
    let multipart_init_json: serde_json::Value =
        serde_json::from_slice(&multipart_init_body).expect("multipart init response JSON");
    let multipart_upload_id = multipart_init_json["data"]["upload_id"]
        .as_str()
        .expect("multipart init should return upload_id")
        .to_string();
    let multipart_file_id = multipart_init_json["data"]["file_id"]
        .as_str()
        .expect("multipart init should return file_id")
        .to_string();

    let part_bytes = b"part-payload".to_vec();
    let multipart_upload_body = multipart_part_body(
        "mp-runtime-part-boundary",
        &multipart_file_id,
        &multipart_upload_id,
        1,
        &part_bytes,
    );
    let multipart_upload_request = test::TestRequest::post()
        .uri("/api/v1/files/multipart/upload")
        .insert_header((
            header::CONTENT_TYPE,
            "multipart/form-data; boundary=mp-runtime-part-boundary",
        ))
        .set_payload(multipart_upload_body)
        .to_request();
    let multipart_upload_response = test::call_service(&app, multipart_upload_request).await;
    let multipart_upload_body =
        assert_status_ok(multipart_upload_response, "multipart upload").await;
    let multipart_upload_json: serde_json::Value =
        serde_json::from_slice(&multipart_upload_body).expect("multipart upload response JSON");
    let part_etag = multipart_upload_json["data"]["etag"]
        .as_str()
        .expect("multipart upload should return etag")
        .to_string();

    let multipart_complete_request = test::TestRequest::post()
        .uri("/api/v1/files/multipart/complete")
        .set_json(json!({
            "file_id": multipart_file_id,
            "upload_id": multipart_upload_id,
            "bucket": "public",
            "parts": [{
                "part_number": 1,
                "etag": part_etag,
                "size": part_bytes.len() as i64
            }]
        }))
        .to_request();
    let multipart_complete_response = test::call_service(&app, multipart_complete_request).await;
    assert_status_ok(multipart_complete_response, "multipart complete").await;

    let presigned_file_id = generate_file_id(
        APP_ID,
        1001,
        AttachmentEncryptType::None,
        FileContentType::Text,
        "public",
    );
    let presigned_upload_request = test::TestRequest::post()
        .uri("/api/v1/files/presigned/upload")
        .insert_header(("X-App-Id", APP_ID.to_string()))
        .set_json(json!({
            "bucket": "public",
            "filename": "presigned.txt",
            "client_file_id": presigned_file_id,
            "size": 18,
            "expires_in": 600
        }))
        .to_request();
    let presigned_upload_response = test::call_service(&app, presigned_upload_request).await;
    let presigned_upload_body =
        assert_status_ok(presigned_upload_response, "presigned upload").await;
    let presigned_upload_json: serde_json::Value =
        serde_json::from_slice(&presigned_upload_body).expect("presigned upload response JSON");
    let presigned_file_id = presigned_upload_json["data"]["file_id"]
        .as_str()
        .expect("presigned upload should return file_id")
        .to_string();
    storage.put_object("public", &presigned_file_id, b"presigned object");

    let confirm_upload_request = test::TestRequest::post()
        .uri("/api/v1/files/presigned/confirm")
        .set_json(json!({
            "bucket": "public",
            "file_id": presigned_file_id,
            "etag": "etag-presigned"
        }))
        .to_request();
    let confirm_upload_response = test::call_service(&app, confirm_upload_request).await;
    assert_status_ok(confirm_upload_response, "confirm upload").await;

    let presigned_download_request = test::TestRequest::post()
        .uri("/api/v1/files/presigned/download")
        .set_json(json!({
            "bucket": "public",
            "file_id": presigned_file_id,
            "expires_in": 600
        }))
        .to_request();
    let presigned_download_response = test::call_service(&app, presigned_download_request).await;
    assert_status_ok(presigned_download_response, "presigned download").await;

    let presigned_multipart_file_id = generate_file_id(
        APP_ID,
        1001,
        AttachmentEncryptType::None,
        FileContentType::Text,
        "public",
    );
    let presigned_multipart_init_request = test::TestRequest::post()
        .uri("/api/v1/files/presigned/multipart/init")
        .insert_header(("X-App-Id", APP_ID.to_string()))
        .set_json(json!({
            "bucket": "public",
            "filename": "presigned-multipart.txt",
            "client_file_id": presigned_multipart_file_id,
            "size": 9,
            "expires_in": 600
        }))
        .to_request();
    let presigned_multipart_init_response =
        test::call_service(&app, presigned_multipart_init_request).await;
    let presigned_multipart_init_body = assert_status_ok(
        presigned_multipart_init_response,
        "presigned multipart init",
    )
    .await;
    let presigned_multipart_init_json: serde_json::Value =
        serde_json::from_slice(&presigned_multipart_init_body)
            .expect("presigned multipart init response JSON");
    let presigned_multipart_file_id = presigned_multipart_init_json["data"]["file_id"]
        .as_str()
        .expect("presigned multipart init should return file_id")
        .to_string();
    let presigned_multipart_upload_id = presigned_multipart_init_json["data"]["upload_id"]
        .as_str()
        .expect("presigned multipart init should return upload_id")
        .to_string();
    storage
        .upload_part(
            "public",
            &presigned_multipart_file_id,
            &presigned_multipart_upload_id,
            1,
            b"presigned".to_vec(),
        )
        .await
        .expect("test storage direct part upload should succeed");

    let confirm_multipart_request = test::TestRequest::post()
        .uri("/api/v1/files/presigned/multipart/complete")
        .set_json(json!({
            "bucket": "public",
            "file_id": presigned_multipart_file_id,
            "upload_id": presigned_multipart_upload_id,
            "parts": [{
                "part_number": 1,
                "etag": "etag-1",
                "size": 9
            }]
        }))
        .to_request();
    let confirm_multipart_response = test::call_service(&app, confirm_multipart_request).await;
    assert_status_ok(confirm_multipart_response, "confirm multipart").await;

    let metrics_request = test::TestRequest::get().uri("/metrics").to_request();
    let metrics_response = test::call_service(&app, metrics_request).await;
    assert!(metrics_response.status().is_success());
    let metrics_body = test::read_body(metrics_response).await;
    let metrics =
        String::from_utf8(metrics_body.to_vec()).expect("metrics response should be utf8");

    assert_metric_line(
        &metrics,
        "backend_file_operations_total{operation=\"upload\",status=\"ok\"} 1",
    );
    assert_metric_line(
        &metrics,
        "backend_file_operations_total{operation=\"download\",status=\"ok\"} 1",
    );
    assert_metric_line(
        &metrics,
        "backend_file_operations_total{operation=\"download\",status=\"error\"} 1",
    );
    assert_metric_line(
        &metrics,
        "backend_file_operations_total{operation=\"multipart_init\",status=\"ok\"} 1",
    );
    assert_metric_line(
        &metrics,
        "backend_file_operations_total{operation=\"multipart_upload\",status=\"ok\"} 1",
    );
    assert_metric_line(
        &metrics,
        "backend_file_operations_total{operation=\"multipart_complete\",status=\"ok\"} 1",
    );
    assert_metric_line(
        &metrics,
        "backend_file_operations_total{operation=\"presigned_upload\",status=\"ok\"} 1",
    );
    assert_metric_line(
        &metrics,
        "backend_file_operations_total{operation=\"presigned_download\",status=\"ok\"} 1",
    );
    assert_metric_line(
        &metrics,
        "backend_file_operations_total{operation=\"confirm_upload\",status=\"ok\"} 1",
    );
    assert_metric_line(
        &metrics,
        "backend_file_operations_total{operation=\"confirm_multipart\",status=\"ok\"} 1",
    );
    assert_metric_line(
        &metrics,
        &format!(
            "backend_file_bytes_total{{direction=\"upload\"}} {}",
            single_file_bytes.len() + part_bytes.len()
        ),
    );
    assert_metric_line(
        &metrics,
        &format!(
            "backend_file_bytes_total{{direction=\"download\"}} {}",
            single_file_bytes.len()
        ),
    );
    assert_metric_line(
        &metrics,
        "backend_file_multipart_parts_total{operation=\"multipart_upload\",status=\"ok\"} 1",
    );
    assert!(
        !metrics.contains(&single_file_id),
        "metrics must not expose file_id labels"
    );
    assert!(
        !metrics.contains("runtime.txt"),
        "metrics must not expose filenames"
    );
}

#[actix_web::test]
async fn incomplete_single_upload_multipart_does_not_create_file_record_or_object() {
    let temp_dir = TempDir::new().expect("temp dir");
    let fs_config = test_filesystem_config(&temp_dir);
    let storage: Arc<dyn StorageBackend> =
        Arc::new(LocalStorageBackend::new(fs_config.local.clone()));
    storage.init().await.expect("storage init");

    let repository = Arc::new(CountingFileRepository::default());
    let file_service = Arc::new(RwLock::new(FileService::new(
        storage,
        fs_config.clone(),
        repository.clone(),
        None,
    )));

    let tenant_id = Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid tenant uuid");
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(AppConfig::default()))
            .app_data(test_i18n())
            .app_data(web::Data::new(file_service))
            .wrap_fn(move |req, srv| {
                req.extensions_mut().insert(AuthenticatedUser {
                    user_id: 1001,
                    tenant_id,
                });
                srv.call(req)
            })
            .configure(file::configure),
    )
    .await;

    let boundary = "mp-boundary";
    let client_file_id = generate_file_id(
        APP_ID,
        1001,
        AttachmentEncryptType::None,
        FileContentType::Text,
        "public",
    );
    let body = partial_upload_body(boundary, &client_file_id);

    let request = test::TestRequest::post()
        .uri("/api/v1/files/upload")
        .insert_header((
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={boundary}"),
        ))
        .set_payload(body)
        .to_request();

    let response = test::call_service(&app, request).await;

    assert_ne!(response.status(), StatusCode::OK);
    assert_eq!(repository.create_count(), 0);

    let mut uploaded_files = Vec::new();
    collect_files(temp_dir.path(), &mut uploaded_files);
    assert!(
        uploaded_files.is_empty(),
        "incomplete upload should not create storage objects: {:?}",
        uploaded_files
    );
}

#[actix_web::test]
async fn socket_aborted_single_upload_does_not_create_file_record_or_object() {
    let temp_dir = TempDir::new().expect("temp dir");
    let fs_config = test_filesystem_config(&temp_dir);
    let storage: Arc<dyn StorageBackend> =
        Arc::new(LocalStorageBackend::new(fs_config.local.clone()));
    storage.init().await.expect("storage init");

    let repository = Arc::new(CountingFileRepository::default());
    let file_service = Arc::new(RwLock::new(FileService::new(
        storage,
        fs_config.clone(),
        repository.clone(),
        None,
    )));

    let tenant_id = Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid tenant uuid");
    let srv = actix_test::start(move || {
        App::new()
            .app_data(web::Data::new(AppConfig::default()))
            .app_data(test_i18n())
            .app_data(web::Data::new(file_service.clone()))
            .wrap_fn(move |req, srv| {
                req.extensions_mut().insert(AuthenticatedUser {
                    user_id: 1001,
                    tenant_id,
                });
                srv.call(req)
            })
            .configure(file::configure)
    });

    let boundary = "mp-boundary";
    let client_file_id = generate_file_id(
        APP_ID,
        1001,
        AttachmentEncryptType::None,
        FileContentType::Text,
        "public",
    );
    let body = partial_upload_body(boundary, &client_file_id);
    let url = reqwest::Url::parse(&srv.url("/api/v1/files/upload")).expect("server url");
    let host = url.host_str().expect("server host").to_string();
    let port = url.port_or_known_default().expect("server port");
    let path = url.path().to_string();

    tokio::task::spawn_blocking(move || {
        let mut stream = TcpStream::connect((host.as_str(), port)).expect("connect test server");
        let declared_len = body.len() + 4096;
        let request = format!(
            "POST {path} HTTP/1.1\r\n\
             Host: {host}:{port}\r\n\
             Content-Type: multipart/form-data; boundary={boundary}\r\n\
             Content-Length: {declared_len}\r\n\
             Connection: close\r\n\r\n\
             {body}"
        );
        stream
            .write_all(request.as_bytes())
            .expect("write partial request");
        let _ = stream.shutdown(Shutdown::Both);
    })
    .await
    .expect("socket writer task should finish");

    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    assert_eq!(repository.create_count(), 0);

    let mut uploaded_files = Vec::new();
    collect_files(temp_dir.path(), &mut uploaded_files);
    assert!(
        uploaded_files.is_empty(),
        "socket-aborted upload should not create storage objects: {:?}",
        uploaded_files
    );
}

#[actix_web::test]
async fn socket_aborted_multipart_part_does_not_create_part_and_remains_abortable() {
    let temp_dir = TempDir::new().expect("temp dir");
    let fs_config = test_filesystem_config(&temp_dir);
    let storage: Arc<dyn StorageBackend> =
        Arc::new(LocalStorageBackend::new(fs_config.local.clone()));
    storage.init().await.expect("storage init");

    let repository = Arc::new(CountingFileRepository::default());
    let file_service = Arc::new(RwLock::new(FileService::new(
        storage,
        fs_config.clone(),
        repository.clone(),
        None,
    )));

    let client_file_id = generate_file_id(
        APP_ID,
        1001,
        AttachmentEncryptType::None,
        FileContentType::Document,
        "public",
    );
    let init_response = file_service
        .read()
        .await
        .init_multipart(
            1001,
            APP_ID,
            mp_server::models::file::InitMultipartRequest {
                bucket: "public".to_string(),
                filename: "broken.pdf".to_string(),
                client_file_id: client_file_id.clone(),
                size: 8192,
                encrypt_type: AttachmentEncryptType::None,
                md5: None,
                encryption_key: None,
                media_metadata: None,
                media_relation: None,
            },
        )
        .await
        .expect("multipart init should succeed");

    let created_file = repository
        .file(&init_response.file_id)
        .expect("multipart init should create a file record");
    assert_eq!(repository.create_count(), 1);
    assert_eq!(created_file.upload_status, UploadStatus::Uploading);
    assert_eq!(created_file.uploaded_parts, Some(0));

    let service_for_abort = file_service.clone();
    let tenant_id = Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid tenant uuid");
    let srv = actix_test::start(move || {
        App::new()
            .app_data(web::Data::new(AppConfig::default()))
            .app_data(test_i18n())
            .app_data(web::Data::new(file_service.clone()))
            .wrap_fn(move |req, srv| {
                req.extensions_mut().insert(AuthenticatedUser {
                    user_id: 1001,
                    tenant_id,
                });
                srv.call(req)
            })
            .configure(file::configure)
    });

    let boundary = "mp-part-boundary";
    let body = partial_part_upload_body(boundary, &init_response.file_id, &init_response.upload_id);
    let url = reqwest::Url::parse(&srv.url("/api/v1/files/multipart/upload")).expect("server url");
    let host = url.host_str().expect("server host").to_string();
    let port = url.port_or_known_default().expect("server port");
    let path = url.path().to_string();

    tokio::task::spawn_blocking(move || {
        let mut stream = TcpStream::connect((host.as_str(), port)).expect("connect test server");
        let declared_len = body.len() + 4096;
        let request = format!(
            "POST {path} HTTP/1.1\r\n\
             Host: {host}:{port}\r\n\
             Content-Type: multipart/form-data; boundary={boundary}\r\n\
             Content-Length: {declared_len}\r\n\
             Connection: close\r\n\r\n\
             {body}"
        );
        stream
            .write_all(request.as_bytes())
            .expect("write partial part request");
        let _ = stream.shutdown(Shutdown::Both);
    })
    .await
    .expect("socket writer task should finish");

    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    let upload_after_abort = repository
        .file(&init_response.file_id)
        .expect("socket-aborted part upload should keep file record");
    assert_eq!(upload_after_abort.upload_status, UploadStatus::Uploading);
    assert_eq!(upload_after_abort.uploaded_parts, Some(0));

    let mut storage_files = Vec::new();
    collect_files(temp_dir.path(), &mut storage_files);
    assert!(
        storage_files.is_empty(),
        "socket-aborted part upload should not create part objects: {:?}",
        storage_files
    );

    service_for_abort
        .read()
        .await
        .abort_multipart(&init_response.file_id, &init_response.upload_id)
        .await
        .expect("upload should remain abortable after socket-aborted part");

    let aborted_file = repository
        .file(&init_response.file_id)
        .expect("abort should keep file record for audit/status");
    assert_eq!(aborted_file.upload_status, UploadStatus::Failed);
    assert!(aborted_file.deleted_at.is_some());

    let mut files_after_abort = Vec::new();
    collect_files(temp_dir.path(), &mut files_after_abort);
    assert!(
        files_after_abort.is_empty(),
        "abort should clean multipart temp directories: {:?}",
        files_after_abort
    );
}
