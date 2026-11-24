//! Encodes and uploads monthly audit partitions as Parquet.

use crate::config::{BucketConfig, BucketPolicy, FileSystemConfig};
use crate::partition_maintainer::{
    AuditArchiveCursor, AuditArchiveRequest, AuditPartitionArchiver, AuditPartitionReader,
};
use crate::storage::{StorageBackend, PLATFORM_EXPORTS_BUCKET};
use parquet::{
    basic::Compression,
    data_type::{ByteArray, ByteArrayType, Int64Type},
    file::{properties::WriterProperties, writer::SerializedFileWriter},
    schema::parser::parse_message_type,
};
use serde_json::Value;
use std::{fs::File, io::SeekFrom, sync::Arc};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

const PAGE_ROWS: i32 = 1000;
const MULTIPART_SIZE: u64 = 16 * 1024 * 1024;
const MAX_PARTS: u64 = 10_000;
const PARQUET_SCHEMA: &str = "message audit_log {
    REQUIRED INT64 id;
    REQUIRED BYTE_ARRAY tenant_id (UTF8);
    REQUIRED INT64 created_at (TIMESTAMP(MICROS,true));
    REQUIRED BYTE_ARRAY record (UTF8);
}";

/// Archives complete audit partitions under `mp-exports/archive/audit/`.
pub struct ParquetAuditArchiver {
    storage: Arc<dyn StorageBackend>,
}

impl ParquetAuditArchiver {
    /// Creates an archiver for the configured storage backend.
    pub fn new(storage: Arc<dyn StorageBackend>) -> Self {
        Self { storage }
    }

    /// Configures the archive writer independently of user-facing file buckets.
    pub fn from_config(config: &FileSystemConfig) -> Self {
        let mut config = config.clone();
        let archive_bucket = BucketConfig {
            name: PLATFORM_EXPORTS_BUCKET.into(),
            policy: BucketPolicy::Private,
        };
        config.local.buckets = vec![archive_bucket.clone()];
        config.s3.buckets = vec![archive_bucket];
        Self::new(crate::storage::create_storage_backend(&config))
    }

    /// Uploads a closed Parquet file and confirms its size through the object store.
    async fn upload(&self, key: &str, archive: File) -> Result<(), String> {
        let mut file = tokio::fs::File::from_std(archive);
        file.seek(SeekFrom::Start(0))
            .await
            .map_err(|error| error.to_string())?;
        let size = file
            .metadata()
            .await
            .map_err(|error| error.to_string())?
            .len();
        let upload_id = self
            .storage
            .init_multipart(
                PLATFORM_EXPORTS_BUCKET,
                key,
                Some("application/vnd.apache.parquet"),
            )
            .await
            .map_err(|error| format!("initiate audit archive upload: {error}"))?;
        if let Err(error) = self.upload_parts(key, &upload_id, file, size).await {
            let _ = self
                .storage
                .abort_multipart(PLATFORM_EXPORTS_BUCKET, key, &upload_id)
                .await;
            return Err(error);
        }
        let stored_size = self
            .storage
            .get_size(PLATFORM_EXPORTS_BUCKET, key)
            .await
            .map_err(|error| format!("verify audit archive object: {error}"))?;
        if stored_size != size {
            return Err(format!(
                "archive object length mismatch: {stored_size} != {size}"
            ));
        }
        Ok(())
    }

    /// Transfers one part at a time to bound memory during upload.
    async fn upload_parts(
        &self,
        key: &str,
        upload_id: &str,
        mut file: tokio::fs::File,
        size: u64,
    ) -> Result<(), String> {
        let part_size = MULTIPART_SIZE.max(size.div_ceil(MAX_PARTS));
        let mut remaining = size;
        let mut parts = Vec::new();
        while remaining > 0 {
            let len = remaining.min(part_size);
            let mut data = vec![0; usize::try_from(len).map_err(|error| error.to_string())?];
            file.read_exact(&mut data)
                .await
                .map_err(|error| error.to_string())?;
            let part = self
                .storage
                .upload_part(
                    PLATFORM_EXPORTS_BUCKET,
                    key,
                    upload_id,
                    parts.len() as i32 + 1,
                    data,
                )
                .await
                .map_err(|error| format!("transfer audit archive part: {error}"))?;
            parts.push(part);
            remaining -= len;
        }
        self.storage
            .complete_multipart(PLATFORM_EXPORTS_BUCKET, key, upload_id, parts)
            .await
            .map_err(|error| format!("complete audit archive upload: {error}"))?;
        Ok(())
    }
}

#[async_trait::async_trait]
impl AuditPartitionArchiver for ParquetAuditArchiver {
    /// Writes paged audit records, uploads the closed archive and returns the footer's row count.
    async fn archive(
        &self,
        request: AuditArchiveRequest,
        reader: Arc<dyn AuditPartitionReader>,
    ) -> Result<u64, String> {
        let (archive, mut writer) = tokio::task::spawn_blocking(open_parquet)
            .await
            .map_err(|error| error.to_string())??;
        let mut after = None;
        loop {
            let rows = reader
                .read_page(&request.partition.qualified_name, after, PAGE_ROWS)
                .await
                .map_err(|error| error.to_string())?;
            if rows.is_empty() {
                break;
            }
            (writer, after) = tokio::task::spawn_blocking(move || write_page(writer, rows, after))
                .await
                .map_err(|error| error.to_string())??;
        }
        let metadata = tokio::task::spawn_blocking(move || writer.close())
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        let rows = u64::try_from(metadata.file_metadata().num_rows())
            .map_err(|error| error.to_string())?;
        self.upload(&request.archive_key, archive).await?;
        Ok(rows)
    }
}

/// Opens an anonymous spool file and a Snappy-compressed writer over it.
fn open_parquet() -> Result<(File, SerializedFileWriter<File>), String> {
    let archive = tempfile::tempfile().map_err(|error| error.to_string())?;
    let output = archive.try_clone().map_err(|error| error.to_string())?;
    let schema = parse_message_type(PARQUET_SCHEMA).map_err(|error| error.to_string())?;
    let options = WriterProperties::builder()
        .set_compression(Compression::SNAPPY)
        .build();
    let writer = SerializedFileWriter::new(output, Arc::new(schema), Arc::new(options))
        .map_err(|error| error.to_string())?;
    Ok((archive, writer))
}

/// Writes one page as a row group, retaining the complete source record for every row.
fn write_page(
    mut writer: SerializedFileWriter<File>,
    rows: Vec<Value>,
    mut after: Option<AuditArchiveCursor>,
) -> Result<(SerializedFileWriter<File>, Option<AuditArchiveCursor>), String> {
    let mut ids = Vec::with_capacity(rows.len());
    let mut tenants = Vec::with_capacity(rows.len());
    let mut timestamps = Vec::with_capacity(rows.len());
    let mut records = Vec::with_capacity(rows.len());
    for row in rows {
        let cursor = AuditArchiveCursor::from_row(&row)?;
        if after.is_some_and(|previous| cursor <= previous) {
            return Err("audit archive page is not in primary key order".into());
        }
        let tenant = row["tenant_id"].as_str().ok_or("invalid audit tenant id")?;
        ids.push(cursor.id);
        tenants.push(ByteArray::from(tenant.as_bytes().to_vec()));
        timestamps.push(cursor.created_at.timestamp_micros());
        records.push(ByteArray::from(row.to_string().into_bytes()));
        after = Some(cursor);
    }

    let mut group = writer.next_row_group().map_err(|error| error.to_string())?;
    write_column::<Int64Type>(&mut group, &ids)?;
    write_column::<ByteArrayType>(&mut group, &tenants)?;
    write_column::<Int64Type>(&mut group, &timestamps)?;
    write_column::<ByteArrayType>(&mut group, &records)?;
    group.close().map_err(|error| error.to_string())?;
    Ok((writer, after))
}

/// Writes and closes the next required column in the fixed archive schema.
fn write_column<T: parquet::data_type::DataType>(
    group: &mut parquet::file::writer::SerializedRowGroupWriter<'_, File>,
    values: &[T::T],
) -> Result<(), String> {
    let mut column = group
        .next_column()
        .map_err(|error| error.to_string())?
        .ok_or("archive schema column is missing")?;
    column
        .typed::<T>()
        .write_batch(values, None, None)
        .map_err(|error| error.to_string())?;
    column.close().map_err(|error| error.to_string())
}
