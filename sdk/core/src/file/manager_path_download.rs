//! Native file downloads keep the payload and resume journal on blocking workers.

use super::*;
use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::sync::Weak;
use tokio::sync::OwnedMutexGuard;

pub(super) type DownloadPathLocks = StdMutex<HashMap<PathBuf, Weak<Mutex<()>>>>;

#[derive(serde::Serialize, serde::Deserialize)]
struct DownloadResumeSession {
    file_id: String,
    chunk_size: u64,
    total_size: Option<u64>,
    #[serde(default)]
    final_path: Option<PathBuf>,
    #[serde(default)]
    committed_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    completed_chunks: Vec<bool>,
}

struct PathDownload {
    _access: OwnedMutexGuard<()>,
    file: File,
    final_path: PathBuf,
    session: DownloadResumeSession,
    offset: u64,
}

impl FileClient {
    /// Downloads a file to a local path and publishes it after all confirmed bytes arrive.
    pub(super) async fn download_to_path_with_resume(
        &self,
        file_id: &str,
        output_path: &str,
        chunk_size: u64,
        control: Option<TransferExecutionContext>,
    ) -> SdkResult<()> {
        let path = PathBuf::from(output_path);
        let gate = self.download_path_gate(&path);
        let access = if let Some(ctx) = &control {
            let token = ctx.interruption_token();
            tokio::select! {
                access = gate.lock_owned() => access,
                _ = token.cancelled() => return Err(crate::SdkError::operation_cancelled()),
            }
        } else {
            gate.lock_owned().await
        };
        let resume_id = file_id.to_owned();
        let mut download = path_io(move || {
            PathDownload::open(path, resume_id, chunk_size.max(256 * 1024), access)
        })
        .await?;
        while download.session.total_size != Some(download.offset) {
            if let Some(ctx) = &control {
                ctx.check_control().await?;
            }
            let start = download.offset;
            let range_start = i64::try_from(start)
                .map_err(|_| SdkError::file_operation("download offset exceeds the range limit"))?;
            let end = start
                .saturating_add(download.session.chunk_size - 1)
                .min(i64::MAX as u64);
            let fetch = self.fetch_download::<NoopProgressCallback>(
                file_id,
                Some(range_start),
                Some(end as i64),
                None,
                true,
            );
            let response = if let Some(ctx) = &control {
                let token = ctx.interruption_token();
                tokio::select! {
                    result = fetch => result?,
                    _ = token.cancelled() => return Err(crate::SdkError::operation_cancelled()),
                }
            } else {
                fetch.await?
            };
            let total = response.validated_total(start, end, download.session.total_size)?;
            download = path_io(move || download.commit_range(response.data, total)).await?;
            if let Some(ctx) = &control {
                let progress_total = download.session.total_size.unwrap_or(download.offset);
                ctx.update_progress(download.offset, progress_total).await;
            }
        }
        if let Some(ctx) = &control {
            ctx.check_control().await?;
        }
        let total = download.offset;
        path_io(move || download.finish()).await?;
        if let Some(ctx) = &control {
            ctx.update_progress(total, total).await;
        }
        Ok(())
    }

    /// Removes pending files without racing the active worker for the same destination.
    pub(super) async fn cleanup_download_sidecars(&self, output_path: &str) -> SdkResult<()> {
        let path = PathBuf::from(output_path);
        let access = self.download_path_gate(&path).lock_owned().await;
        path_io(move || {
            let _access = access;
            for sidecar in [
                partial_payload_path(&path),
                path.with_extension("resume.json"),
                pending_journal(&path),
            ] {
                remove_sidecar(&sidecar)?;
            }
            Ok(())
        })
        .await
    }

    /// Keys the lock by the journal shared by a destination's staging operations.
    fn download_path_gate(&self, path: &Path) -> Arc<Mutex<()>> {
        let key = path.with_extension("resume.json");
        let mut locks = self.download_paths.lock().unwrap();
        if let Some(gate) = locks.get(&key).and_then(Weak::upgrade) {
            return gate;
        }
        locks.retain(|_, gate| gate.strong_count() > 0);
        let gate = Arc::new(Mutex::new(()));
        locks.insert(key, Arc::downgrade(&gate));
        gate
    }
}

impl FileDownloadPayload {
    /// Checks the returned bytes and reports only an authoritative or observed EOF.
    fn validated_total(
        &self,
        start: u64,
        end: u64,
        expected_total: Option<u64>,
    ) -> SdkResult<Option<u64>> {
        let length = self.data.len() as u64;
        let observed_end = start
            .checked_add(length)
            .ok_or_else(|| SdkError::file_operation("download range overflow"))?;
        let max_length = end - start + 1;
        let invalid =
            || SdkError::file_operation("download response does not match its requested range");
        let total = match self.extent {
            FileDownloadExtent::Whole if start == 0 => Some(length),
            FileDownloadExtent::Eof(total) if total == start => Some(total),
            FileDownloadExtent::Partial {
                start: actual_start,
                end: actual_end,
                total,
            } if actual_start == start
                && actual_end >= start
                && actual_end < total
                && actual_end == end.min(total - 1)
                && observed_end == actual_end + 1 =>
            {
                Some(total)
            }
            FileDownloadExtent::Unspecified if length <= max_length => {
                (length < max_length).then_some(observed_end)
            }
            _ => return Err(invalid()),
        };
        if let Some(expected) = expected_total {
            if total.is_some_and(|total| total != expected) || observed_end > expected {
                return Err(SdkError::file_operation(
                    "download total changed during resume",
                ));
            }
        }
        Ok(total.or(expected_total))
    }
}

impl PathDownload {
    /// Reopens the committed prefix and discards bytes never recorded in the journal.
    fn open(
        final_path: PathBuf,
        file_id: String,
        chunk_size: u64,
        access: OwnedMutexGuard<()>,
    ) -> SdkResult<Self> {
        let parent = final_path
            .parent()
            .ok_or_else(|| SdkError::invalid_input("output path must have parent directory"))?;
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|error| {
                SdkError::file_operation(format!("create download directory failed: {error}"))
            })?;
        }
        let mut session = match fs::read(final_path.with_extension("resume.json")) {
            Ok(encoded) => {
                serde_json::from_slice::<DownloadResumeSession>(&encoded).map_err(|error| {
                    SdkError::serialization(format!("decode resume session failed: {error}"))
                })?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => DownloadResumeSession {
                file_id: file_id.clone(),
                chunk_size,
                total_size: None,
                final_path: Some(final_path.clone()),
                committed_bytes: Some(0),
                completed_chunks: Vec::new(),
            },
            Err(error) => {
                return Err(SdkError::file_operation(format!(
                    "read resume session failed: {error}"
                )))
            }
        };
        if session.file_id != file_id
            || session
                .final_path
                .as_ref()
                .is_some_and(|path| path != &final_path)
        {
            return Err(SdkError::invalid_input(
                "file or destination differs from its resume session",
            ));
        }
        session.final_path = Some(final_path.clone());
        let committed = session.take_committed_prefix();
        if committed > 0 && session.chunk_size != chunk_size {
            return Err(SdkError::invalid_input(
                "chunk size differs from its resume session",
            ));
        }
        session.chunk_size = chunk_size;
        if session.total_size.is_some_and(|total| committed > total) {
            return Err(SdkError::file_operation(
                "resume offset exceeds the file size",
            ));
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(partial_payload_path(&final_path))
            .map_err(|error| {
                SdkError::file_operation(format!("open partial download failed: {error}"))
            })?;
        let length = file
            .metadata()
            .map_err(|error| {
                SdkError::file_operation(format!("read partial download length failed: {error}"))
            })?
            .len();
        let offset = if length < committed {
            length / chunk_size * chunk_size
        } else {
            committed
        };
        file.set_len(offset).map_err(|error| {
            SdkError::file_operation(format!("restore partial download length failed: {error}"))
        })?;
        Ok(Self {
            _access: access,
            file,
            final_path,
            session,
            offset,
        })
    }

    /// Commits a verified byte range and atomically replaces the resume journal.
    fn commit_range(mut self, data: Bytes, total: Option<u64>) -> SdkResult<Self> {
        if !data.is_empty() {
            self.file
                .seek(SeekFrom::Start(self.offset))
                .and_then(|_| self.file.write_all(&data))
                .and_then(|_| self.file.sync_data())
                .map_err(|error| {
                    SdkError::file_operation(format!("write download range failed: {error}"))
                })?;
        }
        self.offset += data.len() as u64;
        self.session.committed_bytes = Some(self.offset);
        self.session.total_size = total;
        let encoded = serde_json::to_vec(&self.session).map_err(|error| {
            SdkError::serialization(format!("encode resume session failed: {error}"))
        })?;
        let pending = pending_journal(&self.final_path);
        File::create(&pending)
            .and_then(|mut journal| {
                journal.write_all(&encoded)?;
                journal.sync_all()
            })
            .and_then(|_| fs::rename(&pending, self.final_path.with_extension("resume.json")))
            .map_err(|error| {
                SdkError::file_operation(format!("persist resume session failed: {error}"))
            })?;
        Ok(self)
    }

    /// Publishes the synchronized payload and retires the journal under the destination lock.
    fn finish(self) -> SdkResult<()> {
        let Self {
            _access,
            file,
            final_path,
            session,
            offset,
        } = self;
        if session.total_size != Some(offset) {
            return Err(SdkError::file_operation(
                "download completed without a confirmed final offset",
            ));
        }
        file.sync_all().map_err(|error| {
            SdkError::file_operation(format!("sync downloaded file failed: {error}"))
        })?;
        drop(file);
        fs::rename(partial_payload_path(&final_path), &final_path).map_err(|error| {
            SdkError::file_operation(format!("publish downloaded file failed: {error}"))
        })?;
        if let Err(error) = remove_sidecar(&final_path.with_extension("resume.json")) {
            tracing::warn!(error = %error, "Failed to remove a completed download journal");
        }
        Ok(())
    }
}

impl DownloadResumeSession {
    /// Migrates the old contiguous chunk prefix, whose recorded total was an observed offset.
    fn take_committed_prefix(&mut self) -> u64 {
        if let Some(offset) = self.committed_bytes {
            return offset;
        }
        let count = self
            .completed_chunks
            .iter()
            .take_while(|&&complete| complete)
            .count() as u64;
        let full_prefix = count.saturating_mul(self.chunk_size);
        let offset = full_prefix.min(self.total_size.take().unwrap_or(full_prefix));
        self.completed_chunks.clear();
        offset
    }
}

/// Runs a filesystem phase without occupying an async worker.
async fn path_io<T: Send + 'static>(
    operation: impl FnOnce() -> SdkResult<T> + Send + 'static,
) -> SdkResult<T> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|error| {
            SdkError::file_operation(format!("download file worker failed: {error}"))
        })?
}

/// Returns the sibling used to stage the next journal revision.
fn pending_journal(path: &Path) -> PathBuf {
    path.with_extension("resume.json.part")
}

/// Keeps the payload separate even when the requested destination ends in `.part`.
fn partial_payload_path(path: &Path) -> PathBuf {
    let partial = path.with_extension("part");
    if partial == path {
        path.with_extension("download.part")
    } else {
        partial
    }
}

/// Removes an optional download sidecar.
fn remove_sidecar(path: &Path) -> SdkResult<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(SdkError::file_operation(format!(
            "remove download sidecar failed: {error}"
        ))),
    }
}
