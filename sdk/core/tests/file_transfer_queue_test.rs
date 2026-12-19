use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc, Mutex as StdMutex,
};

use async_trait::async_trait;
use mp_sdk_core::{
    FileMultipartTransferStateStore, FileTransferExecutor, FileTransferKind, FileTransferQueue,
    FileTransferRequest, FileTransferStatus, FileTransferTask, FileTransferTaskStore,
    MemoryFileMultipartTransferStateStore, MemoryFileTransferTaskStore, MultipartPartStatus,
    MultipartTransferSession, SdkError, SdkResult, SdkStorageFileMultipartTransferStateStore,
    SdkStorageFileTransferTaskStore, TransferExecutionContext,
};
use tokio::sync::oneshot;
use tokio::time::{sleep, Duration};

/// Concurrent transfer snapshots must leave both IDs in the SQLite index.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn should_restore_both_task_snapshots_after_concurrent_writes() {
    use mp_sdk_core::storage::rusqlite_impl::RusqliteSdkStorage;

    // given
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("tasks.sqlite");
    let path = db_path.to_str().unwrap();
    let storage = Arc::new(RusqliteSdkStorage::new_with_app_id(path, 42).await.unwrap());
    let store = SdkStorageFileTransferTaskStore::new(storage);
    let task = |task_id: &str| FileTransferTask {
        task_id: task_id.into(),
        kind: FileTransferKind::Upload,
        status: FileTransferStatus::Paused,
        file_id: None,
        filename: Some("fixture.bin".into()),
        local_path: None,
        bucket: "private".into(),
        total_bytes: 8,
        transferred_bytes: 4,
        error_message: None,
        failure_code: None,
        dedupe_key: None,
        created_at: 1,
        updated_at: 2,
    };

    // when
    let (first, second) = tokio::join!(store.save_task(task("a")), store.save_task(task("b")));
    first.unwrap();
    second.unwrap();
    drop(store);

    // then
    let reopened = Arc::new(RusqliteSdkStorage::new_with_app_id(path, 42).await.unwrap());
    let store = SdkStorageFileTransferTaskStore::new(reopened);
    let snapshots = store.load_tasks().await.unwrap();
    let ids: Vec<_> = snapshots.iter().map(|task| task.task_id.as_str()).collect();
    assert_eq!(ids, ["a", "b"]);
}

/// A persisted upload can resume with the original task ID and bytes after reopening SQLite.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn should_resume_a_pending_upload_after_reopening_the_queue() {
    use mp_sdk_core::storage::rusqlite_impl::RusqliteSdkStorage;

    struct RecordingUpload(tokio::sync::mpsc::UnboundedSender<(String, FileTransferRequest)>);

    #[async_trait(?Send)]
    impl FileTransferExecutor for RecordingUpload {
        /// Captures the request that the restored queue actually dispatches.
        async fn execute_upload(
            &self,
            request: FileTransferRequest,
            context: TransferExecutionContext,
        ) -> SdkResult<Option<String>> {
            self.0
                .send((context.task_id().to_owned(), request))
                .unwrap();
            Ok(Some("restored-server-file".into()))
        }

        /// The fixture dispatches uploads only.
        async fn execute_download(
            &self,
            _: FileTransferRequest,
            _: TransferExecutionContext,
        ) -> SdkResult<Option<String>> {
            panic!("unexpected download");
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("tasks.sqlite");
    let path = path.to_str().unwrap();
    let data: Vec<_> = (0..2 * 1024 * 1024 + 37)
        .map(|offset| (offset % 251) as u8)
        .collect();
    let (sent, mut uploads) = tokio::sync::mpsc::unbounded_channel();
    let executor = Arc::new(RecordingUpload(sent));
    let original = {
        let storage = Arc::new(RusqliteSdkStorage::new_with_app_id(path, 42).await.unwrap());
        let store = Arc::new(SdkStorageFileTransferTaskStore::new(storage));
        let queue = FileTransferQueue::new_with_task_store(executor.clone(), 1, 1, store);
        queue.pause_all_uploads().await.unwrap();
        queue
            .enqueue_upload(
                FileTransferRequest::upload_bytes(data.clone(), "queued.bin".into())
                    .with_bucket("private".into()),
            )
            .await
            .unwrap()
    };

    let storage = Arc::new(RusqliteSdkStorage::new_with_app_id(path, 42).await.unwrap());
    let store = Arc::new(SdkStorageFileTransferTaskStore::new(storage));
    let snapshots = store.load_tasks().await.unwrap();
    let reopened = FileTransferQueue::new_with_task_store_and_restored_tasks(
        executor,
        1,
        1,
        store.clone(),
        snapshots,
    );
    assert_eq!(
        reopened.get_task(&original.task_id).await.unwrap().status,
        FileTransferStatus::Paused
    );
    reopened.resume_task(&original.task_id).await.unwrap();
    let (task_id, request) = tokio::time::timeout(Duration::from_secs(3), uploads.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(task_id, original.task_id);
    assert_eq!(request.bucket, "private");
    assert_eq!(request.filename.as_deref(), Some("queued.bin"));
    assert_eq!(request.file_data.unwrap(), data);
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let snapshots = store.load_tasks().await.unwrap();
            if snapshots.iter().any(|task| {
                task.task_id == original.task_id && task.status == FileTransferStatus::Completed
            }) {
                assert!(store
                    .load_upload_payload(&original.task_id)
                    .await
                    .unwrap()
                    .is_none());
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

/// A partially saved payload stays unpublished and can be reclaimed after reopening SQLite.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn should_reclaim_partial_upload_staging_after_reopening_the_queue() {
    use mp_sdk_core::storage::rusqlite_impl::RusqliteSdkStorage;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("tasks.sqlite");
    let path = path.to_str().unwrap();
    let payload = vec![43; 1024 * 1024 + 19];
    let task = FileTransferTask {
        task_id: "staged-upload".into(),
        kind: FileTransferKind::Upload,
        status: FileTransferStatus::Pending,
        file_id: None,
        filename: Some("queued.bin".into()),
        local_path: None,
        bucket: "private".into(),
        total_bytes: payload.len() as u64,
        transferred_bytes: 0,
        error_message: None,
        failure_code: None,
        dedupe_key: None,
        created_at: 1,
        updated_at: 1,
    };
    {
        let storage = Arc::new(RusqliteSdkStorage::new_with_app_id(path, 42).await.unwrap());
        let store = SdkStorageFileTransferTaskStore::new(storage);
        let index = rusqlite::Connection::open(path).unwrap();
        index
            .execute_batch(
                "CREATE TRIGGER reject_upload_tail BEFORE INSERT ON session_data
             WHEN NEW.app_id = 42 AND length(NEW.value) = 19 AND substr(NEW.value, 1, 1) = X'2B'
             BEGIN SELECT RAISE(ABORT, 'upload tail rejected'); END;",
            )
            .unwrap();
        let failure = store.save_upload(task.clone(), &payload).await.unwrap_err();
        assert!(failure.to_string().contains("upload tail rejected"));
        assert!(store.load_upload_payload(&task.task_id).await.is_err());
    }

    let storage = Arc::new(RusqliteSdkStorage::new_with_app_id(path, 42).await.unwrap());
    let store = SdkStorageFileTransferTaskStore::new(storage);
    assert!(store.load_tasks().await.unwrap().is_empty());
    assert!(store
        .load_upload_payload(&task.task_id)
        .await
        .unwrap()
        .is_none());
    let index = rusqlite::Connection::open(path).unwrap();
    let orphan_chunks: i64 = index
        .query_row(
            "SELECT count(*) FROM session_data WHERE app_id = 42 AND length(value) = 1048576",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(orphan_chunks, 0);
}

/// Concurrent writes must leave both multipart sessions discoverable after reopening SQLite.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn should_restore_both_multipart_sessions_after_concurrent_writes() {
    use mp_sdk_core::storage::rusqlite_impl::RusqliteSdkStorage;

    // given
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("multipart.sqlite");
    let path = db_path.to_str().unwrap();
    let storage = Arc::new(RusqliteSdkStorage::new_with_app_id(path, 42).await.unwrap());
    let store = SdkStorageFileMultipartTransferStateStore::new(storage);
    let session = |task_id: &str| {
        MultipartTransferSession::new_upload(
            task_id.into(),
            format!("file-{task_id}"),
            format!("upload-{task_id}"),
            "fixture.bin".into(),
            "private".into(),
            8,
            4,
        )
        .unwrap()
    };

    // when
    let (first, second) = tokio::join!(
        store.save_session(session("a")),
        store.save_session(session("b"))
    );
    first.unwrap();
    second.unwrap();
    drop(store);

    // then
    let reopened = Arc::new(RusqliteSdkStorage::new_with_app_id(path, 42).await.unwrap());
    let store = SdkStorageFileMultipartTransferStateStore::new(reopened);
    let sessions = store.load_sessions().await.unwrap();
    let ids: Vec<_> = sessions
        .iter()
        .map(|session| session.task_id.as_str())
        .collect();
    assert_eq!(ids, ["a", "b"]);
}

#[derive(Default)]
struct MockExecutor {
    running: AtomicUsize,
    max_running: AtomicUsize,
}

impl MockExecutor {
    fn enter(&self) {
        let running = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        loop {
            let current = self.max_running.load(Ordering::SeqCst);
            if running <= current {
                break;
            }
            if self
                .max_running
                .compare_exchange(current, running, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                break;
            }
        }
    }

    fn leave(&self) {
        self.running.fetch_sub(1, Ordering::SeqCst);
    }
}

#[async_trait(?Send)]
impl FileTransferExecutor for MockExecutor {
    async fn execute_upload(
        &self,
        _request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        self.enter();
        for step in 1..=5 {
            ctx.check_control().await?;
            ctx.update_progress(step * 10, 50).await;
            sleep(Duration::from_millis(20)).await;
        }
        self.leave();
        Ok(Some(format!("file-{}", ctx.task_id())))
    }

    async fn execute_download(
        &self,
        _request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        self.enter();
        for step in 1..=5 {
            ctx.check_control().await?;
            ctx.update_progress(step * 10, 50).await;
            sleep(Duration::from_millis(20)).await;
        }
        self.leave();
        Ok(None)
    }
}

#[derive(Default)]
struct CountingTaskStore {
    save_count: AtomicUsize,
    inner: MemoryFileTransferTaskStore,
}

impl CountingTaskStore {
    fn save_count(&self) -> usize {
        self.save_count.load(Ordering::SeqCst)
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl FileTransferTaskStore for CountingTaskStore {
    async fn save_task(&self, task: FileTransferTask) -> SdkResult<()> {
        self.save_count.fetch_add(1, Ordering::SeqCst);
        self.inner.save_task(task).await
    }

    async fn load_tasks(&self) -> SdkResult<Vec<FileTransferTask>> {
        self.inner.load_tasks().await
    }

    async fn delete_task(&self, task_id: &str) -> SdkResult<()> {
        self.inner.delete_task(task_id).await
    }
}

struct OutputPathExecutor;

#[derive(Default)]
struct FailingTaskStore {
    fail_next_save: AtomicBool,
    inner: MemoryFileTransferTaskStore,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl FileTransferTaskStore for FailingTaskStore {
    /// Fails one snapshot write before touching stored state.
    async fn save_task(&self, task: FileTransferTask) -> SdkResult<()> {
        if self.fail_next_save.swap(false, Ordering::SeqCst) {
            return Err(SdkError::StorageError(
                "injected task persistence failure".into(),
            ));
        }
        self.inner.save_task(task).await
    }

    /// Reads the last saved snapshots.
    async fn load_tasks(&self) -> SdkResult<Vec<FileTransferTask>> {
        self.inner.load_tasks().await
    }

    /// Removes the stored snapshot by task ID.
    async fn delete_task(&self, task_id: &str) -> SdkResult<()> {
        self.inner.delete_task(task_id).await
    }
}

#[async_trait(?Send)]
impl FileTransferExecutor for OutputPathExecutor {
    async fn execute_upload(
        &self,
        _request: FileTransferRequest,
        _ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        Ok(Some("uploaded-file".to_string()))
    }

    async fn execute_download(
        &self,
        _request: FileTransferRequest,
        _ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        Ok(Some("wasm://cache/file-a".to_string()))
    }
}

struct SuccessAfterSignalExecutor {
    ready: StdMutex<Option<oneshot::Sender<()>>>,
}

impl SuccessAfterSignalExecutor {
    fn new(ready: oneshot::Sender<()>) -> Self {
        Self {
            ready: StdMutex::new(Some(ready)),
        }
    }

    async fn signal_then_succeed(
        &self,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        ctx.update_progress(50, 50).await;
        if let Some(sender) = self.ready.lock().expect("lock signal sender").take() {
            let _ = sender.send(());
        }
        sleep(Duration::from_millis(60)).await;
        Ok(Some(format!("finished-{}", ctx.task_id())))
    }
}

#[async_trait(?Send)]
impl FileTransferExecutor for SuccessAfterSignalExecutor {
    async fn execute_upload(
        &self,
        _request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        self.signal_then_succeed(ctx).await
    }

    async fn execute_download(
        &self,
        _request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        self.signal_then_succeed(ctx).await
    }
}

struct StaleProgressAfterResumeExecutor {
    ready: StdMutex<Option<oneshot::Sender<()>>>,
    release_update: StdMutex<Option<oneshot::Receiver<()>>>,
    updated: StdMutex<Option<oneshot::Sender<()>>>,
    finish: StdMutex<Option<oneshot::Receiver<()>>>,
}

impl StaleProgressAfterResumeExecutor {
    fn new(
        ready: oneshot::Sender<()>,
        release_update: oneshot::Receiver<()>,
        updated: oneshot::Sender<()>,
        finish: oneshot::Receiver<()>,
    ) -> Self {
        Self {
            ready: StdMutex::new(Some(ready)),
            release_update: StdMutex::new(Some(release_update)),
            updated: StdMutex::new(Some(updated)),
            finish: StdMutex::new(Some(finish)),
        }
    }
}

#[async_trait(?Send)]
impl FileTransferExecutor for StaleProgressAfterResumeExecutor {
    async fn execute_upload(
        &self,
        _request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        self.execute_download(_request, ctx).await
    }

    async fn execute_download(
        &self,
        _request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        ctx.check_control().await?;
        let release_update = self
            .release_update
            .lock()
            .expect("lock release receiver")
            .take();
        let finish = self.finish.lock().expect("lock finish receiver").take();
        if let Some(sender) = self.ready.lock().expect("lock ready sender").take() {
            let _ = sender.send(());
        }
        if let Some(receiver) = release_update {
            let _ = receiver.await;
            ctx.update_progress(40, 100).await;
            if let Some(sender) = self.updated.lock().expect("lock updated sender").take() {
                let _ = sender.send(());
            }
            if let Some(receiver) = finish {
                let _ = receiver.await;
            }
            ctx.check_control().await?;
        }
        Ok(None)
    }
}

struct OverlapDetectExecutor {
    active: AtomicUsize,
    max_active: AtomicUsize,
    ready: StdMutex<Option<oneshot::Sender<()>>>,
    release: StdMutex<Option<oneshot::Receiver<()>>>,
}

impl OverlapDetectExecutor {
    fn new(ready: oneshot::Sender<()>, release: oneshot::Receiver<()>) -> Self {
        Self {
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
            ready: StdMutex::new(Some(ready)),
            release: StdMutex::new(Some(release)),
        }
    }

    fn max_active(&self) -> usize {
        self.max_active.load(Ordering::SeqCst)
    }

    fn enter(&self) {
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        loop {
            let current = self.max_active.load(Ordering::SeqCst);
            if active <= current {
                break;
            }
            if self
                .max_active
                .compare_exchange(current, active, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                break;
            }
        }
    }

    fn leave(&self) {
        self.active.fetch_sub(1, Ordering::SeqCst);
    }
}

#[async_trait(?Send)]
impl FileTransferExecutor for OverlapDetectExecutor {
    async fn execute_upload(
        &self,
        _request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        self.enter();
        if let Some(sender) = self.ready.lock().expect("lock ready sender").take() {
            let _ = sender.send(());
        }
        let release = self.release.lock().expect("lock release receiver").take();
        if let Some(receiver) = release {
            let _ = receiver.await;
        }
        let result = ctx.check_control().await.map(|_| Some("done".to_string()));
        self.leave();
        result
    }

    async fn execute_download(
        &self,
        request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        self.execute_upload(request, ctx).await
    }
}

struct LateProgressAfterPauseExecutor {
    ready: StdMutex<Option<oneshot::Sender<()>>>,
    release_progress: StdMutex<Option<oneshot::Receiver<()>>>,
    progressed: StdMutex<Option<oneshot::Sender<()>>>,
    finish: StdMutex<Option<oneshot::Receiver<()>>>,
}

impl LateProgressAfterPauseExecutor {
    fn new(
        ready: oneshot::Sender<()>,
        release_progress: oneshot::Receiver<()>,
        progressed: oneshot::Sender<()>,
        finish: oneshot::Receiver<()>,
    ) -> Self {
        Self {
            ready: StdMutex::new(Some(ready)),
            release_progress: StdMutex::new(Some(release_progress)),
            progressed: StdMutex::new(Some(progressed)),
            finish: StdMutex::new(Some(finish)),
        }
    }
}

#[async_trait(?Send)]
impl FileTransferExecutor for LateProgressAfterPauseExecutor {
    async fn execute_upload(
        &self,
        _request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        ctx.update_progress(10, 100).await;
        if let Some(sender) = self.ready.lock().expect("lock ready sender").take() {
            let _ = sender.send(());
        }
        let release_progress = self
            .release_progress
            .lock()
            .expect("lock release progress receiver")
            .take();
        let finish = self.finish.lock().expect("lock finish receiver").take();
        if let Some(receiver) = release_progress {
            let _ = receiver.await;
            ctx.update_progress(90, 100).await;
            if let Some(sender) = self
                .progressed
                .lock()
                .expect("lock progressed sender")
                .take()
            {
                let _ = sender.send(());
            }
        }
        if let Some(receiver) = finish {
            let _ = receiver.await;
        }
        ctx.check_control().await?;
        Ok(Some("late-progress".to_string()))
    }

    async fn execute_download(
        &self,
        request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        self.execute_upload(request, ctx).await
    }
}

struct AbortAsErrorAfterSignalExecutor {
    ready: StdMutex<Option<oneshot::Sender<()>>>,
    release_error: StdMutex<Option<oneshot::Receiver<()>>>,
}

impl AbortAsErrorAfterSignalExecutor {
    fn new(ready: oneshot::Sender<()>, release_error: oneshot::Receiver<()>) -> Self {
        Self {
            ready: StdMutex::new(Some(ready)),
            release_error: StdMutex::new(Some(release_error)),
        }
    }
}

#[async_trait(?Send)]
impl FileTransferExecutor for AbortAsErrorAfterSignalExecutor {
    async fn execute_upload(
        &self,
        _request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        ctx.update_progress(10, 100).await;
        if let Some(sender) = self.ready.lock().expect("lock ready sender").take() {
            let _ = sender.send(());
        }
        let release_error = self
            .release_error
            .lock()
            .expect("lock release error receiver")
            .take();
        if let Some(receiver) = release_error {
            let _ = receiver.await;
        }
        Err(SdkError::file_operation("transport aborted after control"))
    }

    async fn execute_download(
        &self,
        request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        self.execute_upload(request, ctx).await
    }
}

struct OutOfOrderProgressExecutor {
    first_written: StdMutex<Option<oneshot::Sender<()>>>,
    release_second: StdMutex<Option<oneshot::Receiver<()>>>,
    second_written: StdMutex<Option<oneshot::Sender<()>>>,
    finish: StdMutex<Option<oneshot::Receiver<()>>>,
}

impl OutOfOrderProgressExecutor {
    fn new(
        first_written: oneshot::Sender<()>,
        release_second: oneshot::Receiver<()>,
        second_written: oneshot::Sender<()>,
        finish: oneshot::Receiver<()>,
    ) -> Self {
        Self {
            first_written: StdMutex::new(Some(first_written)),
            release_second: StdMutex::new(Some(release_second)),
            second_written: StdMutex::new(Some(second_written)),
            finish: StdMutex::new(Some(finish)),
        }
    }
}

#[async_trait(?Send)]
impl FileTransferExecutor for OutOfOrderProgressExecutor {
    async fn execute_upload(
        &self,
        _request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        ctx.update_progress(80, 100).await;
        if let Some(sender) = self
            .first_written
            .lock()
            .expect("lock first progress sender")
            .take()
        {
            let _ = sender.send(());
        }
        let release_second = self
            .release_second
            .lock()
            .expect("lock release second receiver")
            .take();
        if let Some(receiver) = release_second {
            let _ = receiver.await;
        }
        ctx.update_progress(40, 100).await;
        if let Some(sender) = self
            .second_written
            .lock()
            .expect("lock second progress sender")
            .take()
        {
            let _ = sender.send(());
        }
        let finish = self.finish.lock().expect("lock finish receiver").take();
        if let Some(receiver) = finish {
            let _ = receiver.await;
        }
        Ok(Some("out-of-order".to_string()))
    }

    async fn execute_download(
        &self,
        request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        self.execute_upload(request, ctx).await
    }
}

struct ShrinkingTotalProgressExecutor {
    first_written: StdMutex<Option<oneshot::Sender<()>>>,
    release_second: StdMutex<Option<oneshot::Receiver<()>>>,
    second_written: StdMutex<Option<oneshot::Sender<()>>>,
    finish: StdMutex<Option<oneshot::Receiver<()>>>,
}

impl ShrinkingTotalProgressExecutor {
    fn new(
        first_written: oneshot::Sender<()>,
        release_second: oneshot::Receiver<()>,
        second_written: oneshot::Sender<()>,
        finish: oneshot::Receiver<()>,
    ) -> Self {
        Self {
            first_written: StdMutex::new(Some(first_written)),
            release_second: StdMutex::new(Some(release_second)),
            second_written: StdMutex::new(Some(second_written)),
            finish: StdMutex::new(Some(finish)),
        }
    }
}

#[async_trait(?Send)]
impl FileTransferExecutor for ShrinkingTotalProgressExecutor {
    async fn execute_upload(
        &self,
        _request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        ctx.update_progress(80, 100).await;
        if let Some(sender) = self
            .first_written
            .lock()
            .expect("lock first progress sender")
            .take()
        {
            let _ = sender.send(());
        }
        let release_second = self
            .release_second
            .lock()
            .expect("lock release second receiver")
            .take();
        if let Some(receiver) = release_second {
            let _ = receiver.await;
        }
        ctx.update_progress(90, 50).await;
        if let Some(sender) = self
            .second_written
            .lock()
            .expect("lock second progress sender")
            .take()
        {
            let _ = sender.send(());
        }
        let finish = self.finish.lock().expect("lock finish receiver").take();
        if let Some(receiver) = finish {
            let _ = receiver.await;
        }
        Ok(Some("shrinking-total".to_string()))
    }

    async fn execute_download(
        &self,
        request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        self.execute_upload(request, ctx).await
    }
}

struct UnknownTotalProgressExecutor {
    progressed: StdMutex<Option<oneshot::Sender<()>>>,
    finish: StdMutex<Option<oneshot::Receiver<()>>>,
}

impl UnknownTotalProgressExecutor {
    fn new(progressed: oneshot::Sender<()>, finish: oneshot::Receiver<()>) -> Self {
        Self {
            progressed: StdMutex::new(Some(progressed)),
            finish: StdMutex::new(Some(finish)),
        }
    }
}

#[async_trait(?Send)]
impl FileTransferExecutor for UnknownTotalProgressExecutor {
    async fn execute_upload(
        &self,
        _request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        ctx.update_progress(80, 0).await;
        if let Some(sender) = self.progressed.lock().expect("lock progress sender").take() {
            let _ = sender.send(());
        }
        let finish = self.finish.lock().expect("lock finish receiver").take();
        if let Some(receiver) = finish {
            let _ = receiver.await;
        }
        Ok(Some("unknown-total".to_string()))
    }

    async fn execute_download(
        &self,
        request: FileTransferRequest,
        ctx: TransferExecutionContext,
    ) -> SdkResult<Option<String>> {
        self.execute_upload(request, ctx).await
    }
}

#[tokio::test]
async fn enqueue_returns_pending_task_and_completes_in_background() {
    let queue = FileTransferQueue::new(Arc::new(MockExecutor::default()), 1, 1);

    let task = queue
        .enqueue_upload(FileTransferRequest::upload_bytes(
            vec![1, 2, 3],
            "a.bin".to_string(),
        ))
        .await
        .expect("enqueue upload");

    assert_eq!(task.kind, FileTransferKind::Upload);
    assert_eq!(task.status, FileTransferStatus::Pending);

    sleep(Duration::from_millis(180)).await;
    let completed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(completed.status, FileTransferStatus::Completed);
    assert_eq!(completed.transferred_bytes, 50);
    assert!(completed.file_id.is_some());
}

#[tokio::test]
async fn pause_race_after_success_keeps_completed_result() {
    let (ready_tx, ready_rx) = oneshot::channel();
    let queue = FileTransferQueue::new(Arc::new(SuccessAfterSignalExecutor::new(ready_tx)), 1, 1);
    let task = queue
        .enqueue_upload(FileTransferRequest::upload_bytes(
            vec![1, 2, 3],
            "race.bin".to_string(),
        ))
        .await
        .expect("enqueue upload");

    ready_rx.await.expect("worker reached success point");
    queue.pause_task(&task.task_id).await.expect("pause task");
    sleep(Duration::from_millis(120)).await;

    let completed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(completed.status, FileTransferStatus::Completed);
    assert_eq!(
        completed.file_id.as_deref(),
        Some(format!("finished-{}", task.task_id).as_str())
    );
}

#[tokio::test]
async fn cancel_race_after_success_keeps_completed_result() {
    let (ready_tx, ready_rx) = oneshot::channel();
    let queue = FileTransferQueue::new(Arc::new(SuccessAfterSignalExecutor::new(ready_tx)), 1, 1);
    let task = queue
        .enqueue_download(FileTransferRequest::download_to_memory(
            "race-file".to_string(),
        ))
        .await
        .expect("enqueue download");

    ready_rx.await.expect("worker reached success point");
    queue.cancel_task(&task.task_id).await.expect("cancel task");
    sleep(Duration::from_millis(120)).await;

    let completed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(completed.status, FileTransferStatus::Completed);
    assert_eq!(
        completed.local_path.as_deref(),
        Some(format!("finished-{}", task.task_id).as_str())
    );
}

#[tokio::test]
async fn stale_paused_attempt_progress_does_not_pollute_resumed_task() {
    let (ready_tx, ready_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let (updated_tx, updated_rx) = oneshot::channel();
    let (finish_tx, finish_rx) = oneshot::channel();
    let queue = FileTransferQueue::new(
        Arc::new(StaleProgressAfterResumeExecutor::new(
            ready_tx, release_rx, updated_tx, finish_rx,
        )),
        1,
        1,
    );
    let task = queue
        .enqueue_download(FileTransferRequest::download_to_memory(
            "file-stale-progress".to_string(),
        ))
        .await
        .expect("enqueue download");

    ready_rx.await.expect("old attempt reached update gate");
    queue.pause_task(&task.task_id).await.expect("pause task");
    queue.resume_task(&task.task_id).await.expect("resume task");
    release_tx.send(()).expect("release old stale update");
    updated_rx.await.expect("old attempt tried to update");

    let pending = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(pending.status, FileTransferStatus::Pending);
    assert_eq!(pending.transferred_bytes, 0);
    assert_eq!(pending.total_bytes, 0);

    finish_tx.send(()).expect("finish old attempt");
}

#[tokio::test]
async fn resume_running_task_does_not_invalidate_active_attempt() {
    let (ready_tx, ready_rx) = oneshot::channel();
    let queue = FileTransferQueue::new(Arc::new(SuccessAfterSignalExecutor::new(ready_tx)), 1, 1);
    let task = queue
        .enqueue_upload(FileTransferRequest::upload_bytes(
            vec![1, 2, 3],
            "running-resume.bin".to_string(),
        ))
        .await
        .expect("enqueue upload");

    ready_rx.await.expect("worker reached success point");
    queue.resume_task(&task.task_id).await.expect("resume task");
    sleep(Duration::from_millis(120)).await;

    let completed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(completed.status, FileTransferStatus::Completed);
    assert_eq!(
        completed.file_id.as_deref(),
        Some(format!("finished-{}", task.task_id).as_str())
    );
}

#[tokio::test]
async fn retry_running_task_does_not_invalidate_active_attempt() {
    let (ready_tx, ready_rx) = oneshot::channel();
    let queue = FileTransferQueue::new(Arc::new(SuccessAfterSignalExecutor::new(ready_tx)), 1, 1);
    let task = queue
        .enqueue_download(FileTransferRequest::download_to_memory(
            "running-retry".to_string(),
        ))
        .await
        .expect("enqueue download");

    ready_rx.await.expect("worker reached success point");
    queue.retry_task(&task.task_id).await.expect("retry task");
    sleep(Duration::from_millis(120)).await;

    let completed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(completed.status, FileTransferStatus::Completed);
    assert_eq!(
        completed.local_path.as_deref(),
        Some(format!("finished-{}", task.task_id).as_str())
    );
}

#[tokio::test]
async fn terminal_noop_controls_do_not_persist_unchanged_snapshot() {
    let store = Arc::new(CountingTaskStore::default());
    let queue =
        FileTransferQueue::new_with_task_store(Arc::new(OutputPathExecutor), 1, 1, store.clone());
    let task = queue
        .enqueue_upload(FileTransferRequest::upload_bytes(
            vec![1, 2, 3],
            "terminal-noop.bin".to_string(),
        ))
        .await
        .expect("enqueue upload");

    sleep(Duration::from_millis(80)).await;
    let completed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(completed.status, FileTransferStatus::Completed);
    sleep(Duration::from_millis(20)).await;
    let save_count = store.save_count();

    queue
        .pause_task(&task.task_id)
        .await
        .expect("pause completed");
    queue
        .cancel_task(&task.task_id)
        .await
        .expect("cancel completed");
    sleep(Duration::from_millis(20)).await;

    assert_eq!(store.save_count(), save_count);
}

#[tokio::test]
async fn completed_upload_without_progress_marks_transferred_as_total_bytes() {
    let queue = FileTransferQueue::new(Arc::new(OutputPathExecutor), 1, 1);
    let task = queue
        .enqueue_upload(FileTransferRequest::upload_bytes(
            vec![1, 2, 3],
            "completion-progress.bin".to_string(),
        ))
        .await
        .expect("enqueue upload");

    sleep(Duration::from_millis(80)).await;

    let completed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(completed.status, FileTransferStatus::Completed);
    assert_eq!(completed.total_bytes, 3);
    assert_eq!(completed.transferred_bytes, completed.total_bytes);
}

/// A pending slot becomes visible only when persistence confirms its state.
#[tokio::test]
async fn failed_upload_admission_or_cancellation_does_not_change_quota_state() {
    let store = Arc::new(FailingTaskStore::default());
    let queue = FileTransferQueue::new_with_task_store(
        Arc::new(MockExecutor::default()),
        1,
        1,
        store.clone(),
    );
    queue.pause_all_uploads().await.unwrap();
    let request = || FileTransferRequest::upload_bytes(vec![1], "upload.bin".into());
    store.fail_next_save.store(true, Ordering::SeqCst);
    assert!(matches!(
        queue.enqueue_upload(request()).await,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::StorageError(_),
            ..
        })
    ));
    assert!(queue
        .list_tasks(Some(FileTransferKind::Upload), None)
        .await
        .is_empty());
    assert!(store.load_tasks().await.unwrap().is_empty());

    let task = queue.enqueue_upload(request()).await.unwrap();
    store.fail_next_save.store(true, Ordering::SeqCst);
    assert!(matches!(
        queue.cancel_task(&task.task_id).await,
        Err(mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::StorageError(_),
            ..
        })
    ));
    assert_eq!(
        queue.get_task(&task.task_id).await.unwrap().status,
        FileTransferStatus::Pending
    );
    assert_eq!(
        store.load_tasks().await.unwrap()[0].status,
        FileTransferStatus::Pending
    );
}

/// Reopening one application store preserves its unfinished count without affecting another app.
#[cfg(not(target_arch = "wasm32"))]
#[tokio::test]
async fn limits_unfinished_uploads_across_concurrent_admission_and_reopen_per_app() {
    use mp_sdk_core::{StorageBackend, StorageFactory};

    let temp = tempfile::tempdir().unwrap();
    let backend = StorageBackend::Rusqlite {
        path: temp
            .path()
            .join("transfer.sqlite")
            .to_string_lossy()
            .into_owned(),
    };
    let make_store = async |app| {
        let storage = StorageFactory::create_sdk_storage_with_app_id(&backend, app)
            .await
            .unwrap();
        Arc::new(SdkStorageFileTransferTaskStore::new(storage))
    };
    let upload =
        |index: usize| FileTransferRequest::upload_bytes(vec![1], format!("upload-{index}.bin"));
    let store = make_store(19).await;
    let executor = Arc::new(MockExecutor::default());
    let queue = FileTransferQueue::new_with_task_store(executor.clone(), 1, 1, store.clone());
    queue.pause_all_uploads().await.unwrap();
    let admitted =
        futures::future::join_all((0..52).map(|index| queue.enqueue_upload(upload(index)))).await;
    assert_eq!(admitted.iter().filter(|result| result.is_ok()).count(), 50);
    for error in admitted.iter().filter_map(|result| result.as_ref().err()) {
        assert_eq!(error.error_code(), 9017);
    }
    let existing = store.load_tasks().await.unwrap();
    assert_eq!(existing.len(), 50);
    let cancelled = &existing[0].task_id;
    queue.cancel_task(cancelled).await.unwrap();
    queue.enqueue_upload(upload(52)).await.unwrap();
    assert_eq!(
        queue.retry_task(cancelled).await.unwrap_err().error_code(),
        9017
    );
    assert_eq!(
        queue.get_task(cancelled).await.unwrap().status,
        FileTransferStatus::Cancelled
    );
    drop(queue);

    let other = make_store(20).await;
    assert!(other.load_tasks().await.unwrap().is_empty());
    let other_queue = FileTransferQueue::new_with_task_store(executor.clone(), 1, 1, other.clone());
    other_queue.pause_all_uploads().await.unwrap();
    other_queue.enqueue_upload(upload(53)).await.unwrap();

    let reopened = make_store(19).await;
    let restored = reopened.load_tasks().await.unwrap();
    assert_eq!(restored.len(), 51);
    assert_eq!(
        restored
            .iter()
            .filter(|task| task.status == FileTransferStatus::Cancelled)
            .count(),
        1
    );
    let queue = FileTransferQueue::new_with_task_store_and_restored_tasks(
        executor, 1, 1, reopened, restored,
    );
    queue.pause_all_uploads().await.unwrap();
    assert_eq!(
        queue
            .enqueue_upload(upload(54))
            .await
            .unwrap_err()
            .error_code(),
        9017
    );
    queue
        .enqueue_download(FileTransferRequest::download_to_memory("file-by-id".into()))
        .await
        .unwrap();
    queue.cancel_task(&existing[1].task_id).await.unwrap();
    queue.enqueue_upload(upload(55)).await.unwrap();
    assert_eq!(
        queue
            .enqueue_upload(upload(56))
            .await
            .unwrap_err()
            .error_code(),
        9017
    );
}

#[tokio::test]
async fn upload_concurrency_limits_running_file_count() {
    let executor = Arc::new(MockExecutor::default());
    let queue = FileTransferQueue::new(executor.clone(), 2, 1);

    for idx in 0..5 {
        queue
            .enqueue_upload(FileTransferRequest::upload_bytes(
                vec![idx],
                format!("{idx}.bin"),
            ))
            .await
            .expect("enqueue upload");
    }

    sleep(Duration::from_millis(260)).await;
    assert_eq!(executor.max_running.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn pause_running_task_interrupts_and_resume_completes() {
    let queue = FileTransferQueue::new(Arc::new(MockExecutor::default()), 1, 1);
    let task = queue
        .enqueue_download(FileTransferRequest::download_to_memory(
            "file-a".to_string(),
        ))
        .await
        .expect("enqueue download");

    sleep(Duration::from_millis(35)).await;
    queue.pause_task(&task.task_id).await.expect("pause task");
    sleep(Duration::from_millis(80)).await;

    let paused = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(paused.status, FileTransferStatus::Paused);
    assert!(paused.transferred_bytes > 0);

    queue.resume_task(&task.task_id).await.expect("resume task");
    sleep(Duration::from_millis(180)).await;

    let completed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(completed.status, FileTransferStatus::Completed);
}

#[tokio::test]
async fn immediate_resume_while_pausing_completes_after_interrupt() {
    let queue = FileTransferQueue::new(Arc::new(MockExecutor::default()), 1, 1);
    let task = queue
        .enqueue_download(FileTransferRequest::download_to_memory(
            "file-resume-pausing".to_string(),
        ))
        .await
        .expect("enqueue download");

    sleep(Duration::from_millis(35)).await;
    queue.pause_task(&task.task_id).await.expect("pause task");
    queue.resume_task(&task.task_id).await.expect("resume task");
    sleep(Duration::from_millis(220)).await;

    let completed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(completed.status, FileTransferStatus::Completed);
}

#[tokio::test]
async fn resume_while_pausing_does_not_start_overlapping_same_task_attempt() {
    let (ready_tx, ready_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let executor = Arc::new(OverlapDetectExecutor::new(ready_tx, release_rx));
    let queue = FileTransferQueue::new(executor.clone(), 2, 1);
    let task = queue
        .enqueue_upload(FileTransferRequest::upload_bytes(
            vec![1, 2, 3],
            "no-overlap.bin".to_string(),
        ))
        .await
        .expect("enqueue upload");

    ready_rx.await.expect("old attempt started");
    queue.pause_task(&task.task_id).await.expect("pause task");
    queue.resume_task(&task.task_id).await.expect("resume task");
    sleep(Duration::from_millis(80)).await;

    assert_eq!(executor.max_active(), 1);
    release_tx.send(()).expect("release old attempt");
    sleep(Duration::from_millis(160)).await;

    let completed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(completed.status, FileTransferStatus::Completed);
}

#[tokio::test]
async fn progress_after_pause_command_does_not_update_pausing_task_snapshot() {
    let (ready_tx, ready_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let (progressed_tx, progressed_rx) = oneshot::channel();
    let (finish_tx, finish_rx) = oneshot::channel();
    let queue = FileTransferQueue::new(
        Arc::new(LateProgressAfterPauseExecutor::new(
            ready_tx,
            release_rx,
            progressed_tx,
            finish_rx,
        )),
        1,
        1,
    );
    let task = queue
        .enqueue_upload(FileTransferRequest::upload_bytes(
            vec![1, 2, 3],
            "late-progress.bin".to_string(),
        ))
        .await
        .expect("enqueue upload");

    ready_rx.await.expect("initial progress written");
    queue.pause_task(&task.task_id).await.expect("pause task");
    let pausing = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(pausing.status, FileTransferStatus::Pausing);
    assert_eq!(pausing.transferred_bytes, 10);

    release_tx.send(()).expect("release late progress");
    progressed_rx.await.expect("late progress attempted");
    let still_pausing = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(still_pausing.status, FileTransferStatus::Pausing);
    assert_eq!(still_pausing.transferred_bytes, 10);

    finish_tx.send(()).expect("finish attempt");
}

#[tokio::test]
async fn abort_error_after_pause_command_keeps_task_paused() {
    let (ready_tx, ready_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let queue = FileTransferQueue::new(
        Arc::new(AbortAsErrorAfterSignalExecutor::new(ready_tx, release_rx)),
        1,
        1,
    );
    let task = queue
        .enqueue_upload(FileTransferRequest::upload_bytes(
            vec![1, 2, 3],
            "abort-error.bin".to_string(),
        ))
        .await
        .expect("enqueue upload");

    ready_rx.await.expect("worker started");
    queue.pause_task(&task.task_id).await.expect("pause task");
    release_tx.send(()).expect("release abort error");
    sleep(Duration::from_millis(80)).await;

    let paused = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(paused.status, FileTransferStatus::Paused);
    assert_eq!(paused.error_message, None);
}

#[tokio::test]
async fn abort_error_after_cancel_command_keeps_task_cancelled() {
    let (ready_tx, ready_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let queue = FileTransferQueue::new(
        Arc::new(AbortAsErrorAfterSignalExecutor::new(ready_tx, release_rx)),
        1,
        1,
    );
    let task = queue
        .enqueue_download(FileTransferRequest::download_to_memory(
            "abort-cancel".to_string(),
        ))
        .await
        .expect("enqueue download");

    ready_rx.await.expect("worker started");
    queue.cancel_task(&task.task_id).await.expect("cancel task");
    release_tx.send(()).expect("release abort error");
    sleep(Duration::from_millis(80)).await;

    let cancelled = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(cancelled.status, FileTransferStatus::Cancelled);
    assert_eq!(cancelled.error_message, None);
}

#[tokio::test]
async fn out_of_order_progress_does_not_regress_running_task_snapshot() {
    let (first_tx, first_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let (second_tx, second_rx) = oneshot::channel();
    let (finish_tx, finish_rx) = oneshot::channel();
    let queue = FileTransferQueue::new(
        Arc::new(OutOfOrderProgressExecutor::new(
            first_tx, release_rx, second_tx, finish_rx,
        )),
        1,
        1,
    );
    let task = queue
        .enqueue_upload(FileTransferRequest::upload_bytes(
            vec![1, 2, 3],
            "out-of-order-progress.bin".to_string(),
        ))
        .await
        .expect("enqueue upload");

    first_rx.await.expect("first progress written");
    let progressed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(progressed.status, FileTransferStatus::Running);
    assert_eq!(progressed.transferred_bytes, 80);

    release_tx.send(()).expect("release second progress");
    second_rx.await.expect("second progress attempted");
    let still_progressed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(still_progressed.status, FileTransferStatus::Running);
    assert_eq!(still_progressed.transferred_bytes, 80);

    finish_tx.send(()).expect("finish transfer");
}

#[tokio::test]
async fn progress_total_does_not_shrink_below_transferred_bytes() {
    let (first_tx, first_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let (second_tx, second_rx) = oneshot::channel();
    let (finish_tx, finish_rx) = oneshot::channel();
    let queue = FileTransferQueue::new(
        Arc::new(ShrinkingTotalProgressExecutor::new(
            first_tx, release_rx, second_tx, finish_rx,
        )),
        1,
        1,
    );
    let task = queue
        .enqueue_upload(FileTransferRequest::upload_bytes(
            vec![1, 2, 3],
            "shrinking-total-progress.bin".to_string(),
        ))
        .await
        .expect("enqueue upload");

    first_rx.await.expect("first progress written");
    let progressed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(progressed.transferred_bytes, 80);
    assert_eq!(progressed.total_bytes, 100);

    release_tx.send(()).expect("release second progress");
    second_rx.await.expect("second progress attempted");
    let still_progressed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(still_progressed.transferred_bytes, 90);
    assert_eq!(still_progressed.total_bytes, 100);
    assert!(still_progressed.total_bytes >= still_progressed.transferred_bytes);

    finish_tx.send(()).expect("finish transfer");
}

#[tokio::test]
async fn unknown_total_progress_keeps_total_at_least_transferred_bytes() {
    let (progressed_tx, progressed_rx) = oneshot::channel();
    let (finish_tx, finish_rx) = oneshot::channel();
    let queue = FileTransferQueue::new(
        Arc::new(UnknownTotalProgressExecutor::new(progressed_tx, finish_rx)),
        1,
        1,
    );
    let task = queue
        .enqueue_download(FileTransferRequest::download_to_memory(
            "unknown-total-progress".to_string(),
        ))
        .await
        .expect("enqueue download");

    progressed_rx.await.expect("unknown total progress written");
    let progressed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(progressed.transferred_bytes, 80);
    assert_eq!(progressed.total_bytes, 80);
    assert!(progressed.total_bytes >= progressed.transferred_bytes);

    finish_tx.send(()).expect("finish transfer");
}

#[tokio::test]
async fn resume_all_while_pausing_completes_after_interrupt() {
    let queue = FileTransferQueue::new(Arc::new(MockExecutor::default()), 1, 1);
    let task = queue
        .enqueue_upload(FileTransferRequest::upload_bytes(
            vec![1, 2, 3],
            "resume-all-pausing.bin".to_string(),
        ))
        .await
        .expect("enqueue upload");

    sleep(Duration::from_millis(35)).await;
    queue.pause_all_uploads().await.expect("pause uploads");
    queue.resume_all_uploads().await.expect("resume uploads");
    sleep(Duration::from_millis(220)).await;

    let completed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(completed.status, FileTransferStatus::Completed);
}

#[tokio::test]
async fn cancel_while_pausing_still_wins_over_resume_intent() {
    let queue = FileTransferQueue::new(Arc::new(MockExecutor::default()), 1, 1);
    let task = queue
        .enqueue_download(FileTransferRequest::download_to_memory(
            "file-cancel-pausing".to_string(),
        ))
        .await
        .expect("enqueue download");

    sleep(Duration::from_millis(35)).await;
    queue.pause_task(&task.task_id).await.expect("pause task");
    queue.cancel_task(&task.task_id).await.expect("cancel task");
    sleep(Duration::from_millis(120)).await;

    let cancelled = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(cancelled.status, FileTransferStatus::Cancelled);
}

#[tokio::test]
async fn cancel_after_resume_while_pausing_removes_pending_retry_intent() {
    let queue = FileTransferQueue::new(Arc::new(MockExecutor::default()), 1, 1);
    let task = queue
        .enqueue_upload(FileTransferRequest::upload_bytes(
            vec![1, 2, 3],
            "cancel-resumed-pausing.bin".to_string(),
        ))
        .await
        .expect("enqueue upload");

    sleep(Duration::from_millis(35)).await;
    queue.pause_task(&task.task_id).await.expect("pause task");
    queue.resume_task(&task.task_id).await.expect("resume task");
    let pending = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(pending.status, FileTransferStatus::Pending);

    queue.cancel_task(&task.task_id).await.expect("cancel task");
    sleep(Duration::from_millis(180)).await;

    let cancelled = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(cancelled.status, FileTransferStatus::Cancelled);
}

#[tokio::test]
async fn pause_all_uploads_prevents_new_uploads_until_resumed() {
    let queue = FileTransferQueue::new(Arc::new(MockExecutor::default()), 1, 1);

    queue.pause_all_uploads().await.expect("pause all uploads");
    let task = queue
        .enqueue_upload(FileTransferRequest::upload_bytes(
            vec![1],
            "blocked.bin".to_string(),
        ))
        .await
        .expect("enqueue upload");

    sleep(Duration::from_millis(80)).await;
    let still_pending = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(still_pending.status, FileTransferStatus::Pending);

    queue
        .resume_all_uploads()
        .await
        .expect("resume all uploads");
    sleep(Duration::from_millis(160)).await;

    let completed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(completed.status, FileTransferStatus::Completed);
}

#[tokio::test]
async fn cancel_pending_task_never_runs() {
    let executor = Arc::new(MockExecutor::default());
    let queue = FileTransferQueue::new(executor.clone(), 1, 1);

    queue.pause_all_downloads().await.expect("pause downloads");
    let task = queue
        .enqueue_download(FileTransferRequest::download_to_memory(
            "file-cancel".to_string(),
        ))
        .await
        .expect("enqueue download");

    queue.cancel_task(&task.task_id).await.expect("cancel task");
    queue
        .resume_all_downloads()
        .await
        .expect("resume downloads");
    sleep(Duration::from_millis(120)).await;

    let cancelled = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(cancelled.status, FileTransferStatus::Cancelled);
    assert_eq!(executor.max_running.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn retry_cancelled_running_task_resets_progress_and_outputs() {
    let queue = FileTransferQueue::new(Arc::new(MockExecutor::default()), 1, 1);
    let task = queue
        .enqueue_download(FileTransferRequest::download_to_memory(
            "file-retry".to_string(),
        ))
        .await
        .expect("enqueue download");

    sleep(Duration::from_millis(35)).await;
    queue.cancel_task(&task.task_id).await.expect("cancel task");
    sleep(Duration::from_millis(80)).await;

    let cancelled = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(cancelled.status, FileTransferStatus::Cancelled);
    assert!(cancelled.transferred_bytes > 0);

    queue.retry_task(&task.task_id).await.expect("retry task");
    let pending = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(pending.status, FileTransferStatus::Pending);
    assert_eq!(pending.transferred_bytes, 0);
    assert_eq!(pending.error_message, None);
    assert_eq!(pending.file_id.as_deref(), Some("file-retry"));
    assert_eq!(pending.local_path, None);
}

#[tokio::test]
async fn resume_paused_task_resets_progress_before_new_attempt() {
    let queue = FileTransferQueue::new(Arc::new(MockExecutor::default()), 1, 1);
    let task = queue
        .enqueue_upload(FileTransferRequest::upload_bytes(
            vec![1, 2, 3],
            "resume-progress.bin".to_string(),
        ))
        .await
        .expect("enqueue upload");

    sleep(Duration::from_millis(35)).await;
    queue.pause_task(&task.task_id).await.expect("pause task");
    sleep(Duration::from_millis(80)).await;

    let paused = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(paused.status, FileTransferStatus::Paused);
    assert!(paused.transferred_bytes > 0);

    queue.resume_task(&task.task_id).await.expect("resume task");
    let pending = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(pending.status, FileTransferStatus::Pending);
    assert_eq!(pending.transferred_bytes, 0);
    assert_eq!(pending.total_bytes, task.total_bytes);
    assert_eq!(pending.error_message, None);
}

#[tokio::test]
async fn download_executor_output_is_persisted_as_task_local_path() {
    let queue = FileTransferQueue::new(Arc::new(OutputPathExecutor), 1, 1);
    let task = queue
        .enqueue_download(FileTransferRequest::download_to_memory(
            "file-a".to_string(),
        ))
        .await
        .expect("enqueue download");

    sleep(Duration::from_millis(80)).await;

    let completed = queue.get_task(&task.task_id).await.expect("task exists");
    assert_eq!(completed.status, FileTransferStatus::Completed);
    assert_eq!(completed.local_path.as_deref(), Some("wasm://cache/file-a"));
}

#[tokio::test]
async fn list_tasks_returns_stable_created_order() {
    let restored_tasks = (0..20)
        .rev()
        .map(|idx| FileTransferTask {
            task_id: format!("task-{idx:02}"),
            kind: FileTransferKind::Upload,
            status: FileTransferStatus::Completed,
            file_id: Some(format!("file-{idx:02}")),
            filename: Some(format!("{idx:02}.bin")),
            local_path: None,
            bucket: "default".to_string(),
            total_bytes: 1,
            transferred_bytes: 1,
            error_message: None,
            failure_code: None,
            dedupe_key: None,
            created_at: idx,
            updated_at: idx,
        })
        .collect::<Vec<_>>();
    let queue = FileTransferQueue::new_with_task_store_and_restored_tasks(
        Arc::new(MockExecutor::default()),
        1,
        1,
        Arc::new(MemoryFileTransferTaskStore::new()),
        restored_tasks,
    );

    let listed = queue.list_tasks(None, None).await;
    let task_ids = listed
        .iter()
        .map(|task| task.task_id.as_str())
        .collect::<Vec<_>>();
    let expected = (0..20)
        .map(|idx| format!("task-{idx:02}"))
        .collect::<Vec<_>>();
    assert_eq!(task_ids, expected);
}

#[tokio::test]
async fn restored_task_snapshot_normalizes_total_to_transferred_bytes() {
    let restored_task = FileTransferTask {
        task_id: "restored-invalid-progress".to_string(),
        kind: FileTransferKind::Download,
        status: FileTransferStatus::Running,
        file_id: Some("file-a".to_string()),
        filename: None,
        local_path: None,
        bucket: "default".to_string(),
        total_bytes: 10,
        transferred_bytes: 80,
        error_message: None,
        failure_code: None,
        dedupe_key: None,
        created_at: 1,
        updated_at: 1,
    };
    let queue = FileTransferQueue::new_with_task_store_and_restored_tasks(
        Arc::new(MockExecutor::default()),
        1,
        1,
        Arc::new(MemoryFileTransferTaskStore::new()),
        vec![restored_task],
    );

    let restored = queue
        .get_task("restored-invalid-progress")
        .await
        .expect("restored task exists");
    assert_eq!(restored.status, FileTransferStatus::Paused);
    assert_eq!(restored.transferred_bytes, 80);
    assert_eq!(restored.total_bytes, 80);
    assert!(restored.total_bytes >= restored.transferred_bytes);
}

#[tokio::test]
async fn cancel_restored_paused_task_without_request_marks_cancelled() {
    let restored_task = FileTransferTask {
        task_id: "restored-cancel".to_string(),
        kind: FileTransferKind::Upload,
        status: FileTransferStatus::Running,
        file_id: None,
        filename: Some("restored-cancel.bin".to_string()),
        local_path: None,
        bucket: "default".to_string(),
        total_bytes: 100,
        transferred_bytes: 40,
        error_message: None,
        failure_code: None,
        dedupe_key: None,
        created_at: 1,
        updated_at: 1,
    };
    let queue = FileTransferQueue::new_with_task_store_and_restored_tasks(
        Arc::new(MockExecutor::default()),
        1,
        1,
        Arc::new(MemoryFileTransferTaskStore::new()),
        vec![restored_task],
    );

    queue
        .cancel_task("restored-cancel")
        .await
        .expect("cancel restored task");

    let cancelled = queue
        .get_task("restored-cancel")
        .await
        .expect("restored task exists");
    assert_eq!(cancelled.status, FileTransferStatus::Cancelled);
}

#[tokio::test]
async fn pause_restored_paused_task_without_request_is_noop() {
    let restored_task = FileTransferTask {
        task_id: "restored-pause-noop".to_string(),
        kind: FileTransferKind::Download,
        status: FileTransferStatus::Running,
        file_id: Some("file-restored".to_string()),
        filename: None,
        local_path: None,
        bucket: "default".to_string(),
        total_bytes: 100,
        transferred_bytes: 40,
        error_message: None,
        failure_code: None,
        dedupe_key: None,
        created_at: 1,
        updated_at: 1,
    };
    let queue = FileTransferQueue::new_with_task_store_and_restored_tasks(
        Arc::new(MockExecutor::default()),
        1,
        1,
        Arc::new(MemoryFileTransferTaskStore::new()),
        vec![restored_task],
    );

    queue
        .pause_task("restored-pause-noop")
        .await
        .expect("pause restored task is no-op");

    let paused = queue
        .get_task("restored-pause-noop")
        .await
        .expect("restored task exists");
    assert_eq!(paused.status, FileTransferStatus::Paused);
}

#[tokio::test]
async fn resume_restored_paused_task_without_request_reports_restart_context() {
    let restored_task = FileTransferTask {
        task_id: "restored-resume".to_string(),
        kind: FileTransferKind::Upload,
        status: FileTransferStatus::Running,
        file_id: None,
        filename: Some("restored-resume.bin".to_string()),
        local_path: None,
        bucket: "default".to_string(),
        total_bytes: 100,
        transferred_bytes: 40,
        error_message: None,
        failure_code: None,
        dedupe_key: None,
        created_at: 1,
        updated_at: 1,
    };
    let queue = FileTransferQueue::new_with_task_store_and_restored_tasks(
        Arc::new(MockExecutor::default()),
        1,
        1,
        Arc::new(MemoryFileTransferTaskStore::new()),
        vec![restored_task],
    );

    let err = queue
        .resume_task("restored-resume")
        .await
        .expect_err("restored task cannot resume without request context");

    assert!(
        err.to_string()
            .contains("transfer was restored after SDK restart"),
        "{err}"
    );
    assert!(
        !err.to_string().contains("transfer task not found"),
        "{err}"
    );
}

#[tokio::test]
async fn retry_restored_failed_task_without_request_reports_restart_context() {
    let restored_task = FileTransferTask {
        task_id: "restored-retry".to_string(),
        kind: FileTransferKind::Download,
        status: FileTransferStatus::Failed,
        file_id: Some("file-restored".to_string()),
        filename: None,
        local_path: None,
        bucket: "default".to_string(),
        total_bytes: 100,
        transferred_bytes: 40,
        error_message: Some("network error".to_string()),
        failure_code: None,
        dedupe_key: None,
        created_at: 1,
        updated_at: 1,
    };
    let queue = FileTransferQueue::new_with_task_store_and_restored_tasks(
        Arc::new(MockExecutor::default()),
        1,
        1,
        Arc::new(MemoryFileTransferTaskStore::new()),
        vec![restored_task],
    );

    let err = queue
        .retry_task("restored-retry")
        .await
        .expect_err("restored task cannot retry without request context");

    assert!(
        err.to_string()
            .contains("transfer was restored after SDK restart"),
        "{err}"
    );
    assert!(
        !err.to_string().contains("transfer task not found"),
        "{err}"
    );
}

#[tokio::test]
async fn resume_all_reports_restored_task_without_blocking_new_uploads() {
    let restored_task = FileTransferTask {
        task_id: "restored-resume-all".to_string(),
        kind: FileTransferKind::Upload,
        status: FileTransferStatus::Running,
        file_id: None,
        filename: Some("restored-resume-all.bin".to_string()),
        local_path: None,
        bucket: "default".to_string(),
        total_bytes: 100,
        transferred_bytes: 40,
        error_message: None,
        failure_code: None,
        dedupe_key: None,
        created_at: 1,
        updated_at: 1,
    };
    let queue = FileTransferQueue::new_with_task_store_and_restored_tasks(
        Arc::new(MockExecutor::default()),
        1,
        1,
        Arc::new(MemoryFileTransferTaskStore::new()),
        vec![restored_task],
    );
    queue.pause_all_uploads().await.expect("pause uploads");

    let err = queue
        .resume_all_uploads()
        .await
        .expect_err("resume all should report restored task failure");

    assert!(err.to_string().contains("restored-resume-all"), "{err}");
    assert!(
        err.to_string()
            .contains("transfer was restored after SDK restart"),
        "{err}"
    );

    let new_task = queue
        .enqueue_upload(FileTransferRequest::upload_bytes(
            vec![1, 2, 3],
            "new-after-resume-all.bin".to_string(),
        ))
        .await
        .expect("enqueue upload after resume all");
    sleep(Duration::from_millis(160)).await;

    let completed = queue
        .get_task(&new_task.task_id)
        .await
        .expect("new task exists");
    assert_eq!(completed.status, FileTransferStatus::Completed);

    let restored = queue
        .get_task("restored-resume-all")
        .await
        .expect("restored task exists");
    assert_eq!(restored.status, FileTransferStatus::Paused);
}

#[tokio::test]
async fn restored_task_normalization_is_written_back_to_task_store() {
    let store = Arc::new(MemoryFileTransferTaskStore::new());
    let restored_task = FileTransferTask {
        task_id: "restored-writeback".to_string(),
        kind: FileTransferKind::Download,
        status: FileTransferStatus::Running,
        file_id: Some("file-writeback".to_string()),
        filename: None,
        local_path: None,
        bucket: "default".to_string(),
        total_bytes: 10,
        transferred_bytes: 80,
        error_message: None,
        failure_code: None,
        dedupe_key: None,
        created_at: 1,
        updated_at: 1,
    };
    store
        .save_task(restored_task.clone())
        .await
        .expect("seed old snapshot");

    let _queue = FileTransferQueue::new_with_task_store_and_restored_tasks(
        Arc::new(MockExecutor::default()),
        1,
        1,
        store.clone(),
        vec![restored_task],
    );

    let mut stored = Vec::new();
    for _ in 0..10 {
        stored = store.load_tasks().await.expect("load persisted tasks");
        if stored.iter().any(|task| {
            task.task_id == "restored-writeback"
                && task.status == FileTransferStatus::Paused
                && task.total_bytes == 80
                && task.transferred_bytes == 80
        }) {
            break;
        }
        sleep(Duration::from_millis(10)).await;
    }

    let persisted = stored
        .iter()
        .find(|task| task.task_id == "restored-writeback")
        .expect("persisted restored snapshot");
    assert_eq!(persisted.status, FileTransferStatus::Paused);
    assert_eq!(persisted.transferred_bytes, 80);
    assert_eq!(persisted.total_bytes, 80);
    assert!(persisted.total_bytes >= persisted.transferred_bytes);
}

#[tokio::test]
async fn restored_unchanged_completed_task_does_not_write_back_to_task_store() {
    let store = Arc::new(CountingTaskStore::default());
    let restored_task = FileTransferTask {
        task_id: "restored-unchanged-completed".to_string(),
        kind: FileTransferKind::Download,
        status: FileTransferStatus::Completed,
        file_id: Some("file-completed".to_string()),
        filename: None,
        local_path: Some("/tmp/completed.bin".to_string()),
        bucket: "default".to_string(),
        total_bytes: 80,
        transferred_bytes: 80,
        error_message: None,
        failure_code: None,
        dedupe_key: None,
        created_at: 1,
        updated_at: 1,
    };

    let _queue = FileTransferQueue::new_with_task_store_and_restored_tasks(
        Arc::new(MockExecutor::default()),
        1,
        1,
        store.clone(),
        vec![restored_task],
    );
    sleep(Duration::from_millis(40)).await;

    assert_eq!(store.save_count(), 0);
}

#[tokio::test]
async fn queue_persists_task_snapshots_on_state_changes() {
    let store = Arc::new(MemoryFileTransferTaskStore::new());
    let queue = FileTransferQueue::new_with_task_store(
        Arc::new(MockExecutor::default()),
        1,
        1,
        store.clone(),
    );

    queue.pause_all_uploads().await.expect("pause uploads");
    let task = queue
        .enqueue_upload(FileTransferRequest::upload_bytes(
            vec![1, 2, 3],
            "persisted.bin".to_string(),
        ))
        .await
        .expect("enqueue upload");

    let stored = store.load_tasks().await.expect("load persisted tasks");
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].task_id, task.task_id);
    assert_eq!(stored[0].status, FileTransferStatus::Pending);

    queue.cancel_task(&task.task_id).await.expect("cancel task");

    let stored = store.load_tasks().await.expect("load persisted tasks");
    let cancelled = stored
        .iter()
        .find(|snapshot| snapshot.task_id == task.task_id)
        .expect("persisted cancelled snapshot");
    assert_eq!(cancelled.status, FileTransferStatus::Cancelled);
}

#[tokio::test]
async fn sdk_storage_task_store_saves_loads_and_deletes_snapshots() {
    let sdk_storage = Arc::new(mp_sdk_core::MemorySdkStorage::new_with_app_id(42));
    let store = SdkStorageFileTransferTaskStore::new(sdk_storage);
    let task = FileTransferTask {
        task_id: "task-a".to_string(),
        kind: FileTransferKind::Download,
        status: FileTransferStatus::Paused,
        file_id: Some("file-a".to_string()),
        filename: None,
        local_path: Some("/tmp/file-a".to_string()),
        bucket: "default".to_string(),
        total_bytes: 1024,
        transferred_bytes: 128,
        error_message: None,
        failure_code: None,
        dedupe_key: None,
        created_at: 1,
        updated_at: 2,
    };

    store.save_task(task.clone()).await.expect("save task");

    let loaded = store.load_tasks().await.expect("load tasks");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].task_id, task.task_id);
    assert_eq!(loaded[0].status, FileTransferStatus::Paused);
    assert_eq!(loaded[0].transferred_bytes, 128);

    store.delete_task(&task.task_id).await.expect("delete task");
    let loaded = store.load_tasks().await.expect("load after delete");
    assert!(loaded.is_empty());
}

#[tokio::test]
async fn memory_multipart_state_store_persists_part_state_updates() {
    let store = MemoryFileMultipartTransferStateStore::new();
    let mut session = MultipartTransferSession::new_upload(
        "task-a".to_string(),
        "file-a".to_string(),
        "upload-a".to_string(),
        "video.mp4".to_string(),
        "default".to_string(),
        10,
        4,
    )
    .expect("create multipart session");

    assert_eq!(session.parts.len(), 3);
    assert!(session
        .parts
        .iter()
        .all(|part| part.status == MultipartPartStatus::Pending));

    session
        .mark_part_uploading(2)
        .expect("mark second part uploading");
    session
        .mark_part_completed(2, Some("etag-2".to_string()))
        .expect("mark second part completed");
    store
        .save_session(session.clone())
        .await
        .expect("save multipart session");

    let loaded = store
        .load_session("task-a")
        .await
        .expect("load multipart session")
        .expect("stored session exists");
    let second_part = loaded.part(2).expect("second part exists");
    assert_eq!(second_part.status, MultipartPartStatus::Completed);
    assert_eq!(second_part.etag.as_deref(), Some("etag-2"));
    assert_eq!(loaded.completed_part_count(), 1);

    store
        .delete_session("task-a")
        .await
        .expect("delete multipart session");
    let loaded = store
        .load_session("task-a")
        .await
        .expect("load after delete");
    assert!(loaded.is_none());
}

#[tokio::test]
async fn sdk_storage_multipart_state_store_restores_sessions() {
    let sdk_storage = Arc::new(mp_sdk_core::MemorySdkStorage::new_with_app_id(42));
    let store = SdkStorageFileMultipartTransferStateStore::new(sdk_storage);
    let mut session = MultipartTransferSession::new_upload(
        "task-b".to_string(),
        "file-b".to_string(),
        "upload-b".to_string(),
        "archive.zip".to_string(),
        "media".to_string(),
        9,
        4,
    )
    .expect("create multipart session");

    session
        .mark_part_failed(3, "network timeout".to_string())
        .expect("mark failed part");
    store
        .save_session(session.clone())
        .await
        .expect("save multipart session");

    let loaded = store.load_sessions().await.expect("load sessions");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].task_id, "task-b");
    assert_eq!(loaded[0].bucket, "media");
    assert_eq!(
        loaded[0].part(3).expect("third part").status,
        MultipartPartStatus::Failed
    );
    assert_eq!(
        loaded[0]
            .part(3)
            .expect("third part")
            .error_message
            .as_deref(),
        Some("network timeout")
    );
}
