#![cfg(all(feature = "im", not(target_arch = "wasm32")))]
//! Native SQLite/transport boundary contracts; all identities and results are synthetic.

use async_trait::async_trait;
use im_protocol::{
    protocol::{
        ApiMethodId, ConversationKind, ConversationRef, MessagesCreateChatRequest,
        MessagesCreateChatResponse,
    },
    wire2::control::MESSAGE_ENVELOPE_V2,
};
use mp_sdk_core::{
    group_channel_session::SessionRpcTransport,
    im::group_operations::{GroupCreationStatus, GroupInvitationStatus, NativeGroupOperations},
    wire2_config::EnvelopeSyncScope,
};
use prost::Message;
use std::{path::PathBuf, sync::Mutex};
use uuid::Uuid;

/// A damaged stored payload cannot silently substitute a new business operation on replay.
#[tokio::test]
async fn should_not_dispatch_a_stored_payload_with_a_different_operation_id() {
    // given
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("groups.sqlite");
    let store =
        NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    let operation = Uuid::from_u128(121);
    store.queue(operation, "保存的操作", &[1]).await.unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    let stored: Vec<u8> = db
        .query_row("SELECT request FROM im_group_operations", [], |row| {
            row.get(0)
        })
        .unwrap();
    let transport = ReplyTransport {
        replies: Mutex::new(
            [Ok(MessagesCreateChatResponse {
                conversation: Some(reference()),
                replayed: Some(false),
                ..Default::default()
            }
            .encode_to_vec())]
            .into_iter()
            .collect(),
        ),
        calls: std::sync::atomic::AtomicUsize::new(0),
    };
    // when / then
    let damaged = [
        Some(Uuid::from_u128(122).to_string()),
        None,
        Some(Uuid::nil().to_string()),
        Some("invalid".into()),
    ]
    .map(|replacement| {
        let mut request = MessagesCreateChatRequest::decode(stored.as_slice()).unwrap();
        request.operation_id = replacement;
        request.encode_to_vec()
    });
    for request in damaged.into_iter().chain(std::iter::once(vec![0xff])) {
        db.execute("UPDATE im_group_operations SET request=?1", [request])
            .unwrap();
        assert!(matches!(
            store.dispatch_next(&transport).await,
            Err(mp_sdk_core::SdkError::StorageError(_))
        ));
        assert_eq!(transport.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(
            store.status(operation).await.unwrap(),
            Some(GroupCreationStatus::Queued)
        );
    }
}

/// A stopped storage executor cannot turn an unpersisted request into a network attempt.
#[tokio::test]
async fn should_refuse_group_work_when_its_storage_executor_has_stopped() {
    // given
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("groups.sqlite");
    let stopped = std::thread::spawn(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let handle = runtime.handle().clone();
        drop(runtime);
        handle
    })
    .join()
    .unwrap();
    let store = NativeGroupOperations::open(&path, scope(), stopped).unwrap();
    let transport = ReplyTransport {
        replies: Mutex::new(Default::default()),
        calls: std::sync::atomic::AtomicUsize::new(0),
    };
    // when / then
    assert!(matches!(
        store.queue(Uuid::from_u128(120), "不能落盘", &[1]).await,
        Err(mp_sdk_core::SdkError::StorageError(_))
    ));
    assert!(matches!(
        store.dispatch_next(&transport).await,
        Err(mp_sdk_core::SdkError::StorageError(_))
    ));
    assert_eq!(transport.calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    let db = rusqlite::Connection::open(path).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM im_group_operations", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

/// An invalid identity or non-file destination cannot create a queue database.
#[tokio::test]
async fn should_refuse_invalid_scopes_and_unsafe_store_destinations() {
    // given
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("groups.sqlite");
    let mut invalid = vec![];
    let mut value = scope();
    value.app_id = 0;
    invalid.push(value);
    let mut value = scope();
    value.account_ref.clear();
    invalid.push(value);
    let mut value = scope();
    value.account_ref = "acct_0".into();
    invalid.push(value);
    let mut value = scope();
    value.account_ref = "acct_-1".into();
    invalid.push(value);
    let mut value = scope();
    value.account_ref = "acct_overflow".into();
    invalid.push(value);
    let mut value = scope();
    value.device_ref.clear();
    invalid.push(value);
    // when / then
    for invalid_scope in invalid {
        assert!(NativeGroupOperations::open(
            &path,
            invalid_scope,
            tokio::runtime::Handle::current()
        )
        .is_err());
        assert!(!path.exists());
    }
    assert!(matches!(
        NativeGroupOperations::open(
            std::path::Path::new("relative.sqlite"),
            scope(),
            tokio::runtime::Handle::current()
        ),
        Err(mp_sdk_core::SdkError::InvalidInput(_))
    ));
    assert!(matches!(
        NativeGroupOperations::open(directory.path(), scope(), tokio::runtime::Handle::current()),
        Err(mp_sdk_core::SdkError::StorageError(_))
    ));
    #[cfg(unix)]
    {
        let destination = directory.path().join("preserved.txt");
        std::fs::write(&destination, b"preserved").unwrap();
        std::os::unix::fs::symlink(&destination, &path).unwrap();
        assert!(matches!(
            NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()),
            Err(mp_sdk_core::SdkError::StorageError(_))
        ));
        assert_eq!(std::fs::read(destination).unwrap(), b"preserved");
    }
}

/// Invalid operations cannot create durable work; exact Unicode and member limits are accepted.
#[tokio::test]
async fn should_validate_group_input_before_persisting_and_accept_exact_limits() {
    // given
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("groups.sqlite");
    let store =
        NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    let owner = scope().account_user_id().unwrap();
    let too_long = "群".repeat(256);
    let too_many: Vec<i64> = (1..=200).collect();
    let cases = [
        (Uuid::nil(), "有效", vec![1]),
        (Uuid::from_u128(100), "  \n", vec![1]),
        (Uuid::from_u128(101), "含\0字符", vec![1]),
        (Uuid::from_u128(102), too_long.as_str(), vec![1]),
        (Uuid::from_u128(103), "有效", vec![]),
        (Uuid::from_u128(104), "有效", vec![owner]),
        (Uuid::from_u128(105), "有效", vec![0, 1]),
        (Uuid::from_u128(106), "有效", vec![-1, 1]),
        (Uuid::from_u128(107), "有效", too_many),
    ];
    // when / then
    for (id, title, users) in cases {
        assert!(
            matches!(
                store.queue(id, title, &users).await,
                Err(mp_sdk_core::SdkError::InvalidInput(_))
            ),
            "case {id}"
        );
        assert_eq!(store.status(id).await.unwrap(), None, "case {id}");
    }
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM im_group_operations", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let operation = Uuid::from_u128(108);
    let title = "群".repeat(255);
    let mut users: Vec<i64> = (1..=199).collect();
    users.extend([owner, 1, 199]);
    store.queue(operation, &title, &users).await.unwrap();
    let stored: Vec<u8> = db
        .query_row("SELECT request FROM im_group_operations", [], |row| {
            row.get(0)
        })
        .unwrap();
    let request = MessagesCreateChatRequest::decode(stored.as_slice()).unwrap();
    assert_eq!(request.title, title);
    assert_eq!(request.users.len(), 199);
    assert_eq!(
        store.status(operation).await.unwrap(),
        Some(GroupCreationStatus::Queued)
    );
}

/// A malformed acknowledgement never settles a potentially committed operation as successful.
#[tokio::test]
async fn should_keep_group_outcomes_unknown_without_a_valid_canonical_receipt() {
    use std::sync::atomic::AtomicUsize;
    // given
    let invalid = [
        vec![0xff],
        vec![],
        MessagesCreateChatResponse {
            replayed: Some(false),
            ..Default::default()
        }
        .encode_to_vec(),
        MessagesCreateChatResponse {
            conversation: Some(ConversationRef {
                kind: ConversationKind::Dm as i32,
                user_lo: 1,
                user_hi: 2,
                ..Default::default()
            }),
            replayed: Some(false),
            ..Default::default()
        }
        .encode_to_vec(),
        MessagesCreateChatResponse {
            conversation: Some(ConversationRef {
                id: 0,
                ..reference()
            }),
            replayed: Some(false),
            ..Default::default()
        }
        .encode_to_vec(),
        MessagesCreateChatResponse {
            conversation: Some(ConversationRef {
                id: -1,
                ..reference()
            }),
            replayed: Some(false),
            ..Default::default()
        }
        .encode_to_vec(),
        MessagesCreateChatResponse {
            conversation: Some(ConversationRef {
                user_lo: 1,
                ..reference()
            }),
            replayed: Some(false),
            ..Default::default()
        }
        .encode_to_vec(),
        MessagesCreateChatResponse {
            conversation: Some(reference()),
            replayed: None,
            ..Default::default()
        }
        .encode_to_vec(),
    ];
    // when / then
    for bytes in invalid {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("groups.sqlite");
        let operation = Uuid::from_u128(48);
        let store =
            NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
        store
            .queue(operation, "等待有效确认", &[9007199254740994])
            .await
            .unwrap();
        let transport = ReplyTransport {
            replies: Mutex::new(
                [
                    Ok(bytes),
                    Ok(MessagesCreateChatResponse {
                        conversation: Some(reference()),
                        replayed: Some(true),
                        ..Default::default()
                    }
                    .encode_to_vec()),
                ]
                .into_iter()
                .collect(),
            ),
            calls: AtomicUsize::new(0),
        };
        assert!(
            matches!(store.dispatch_next(&transport).await,Err(mp_sdk_core::SdkError::SerializationError(message)) if message=="invalid stable group creation receipt")
        );
        assert_eq!(
            store.status(operation).await.unwrap(),
            Some(GroupCreationStatus::Queued)
        );
        assert!(store.dispatch_next(&transport).await.unwrap());
        assert_eq!(
            store.status(operation).await.unwrap(),
            Some(GroupCreationStatus::Created(reference()))
        );
    }
}

/// Allows a credential change while the storage executor is occupied, without faking the store itself.
struct ChangingTransport {
    current: Mutex<EnvelopeSyncScope>,
    observed: tokio::sync::Notify,
    calls: std::sync::atomic::AtomicUsize,
}
#[async_trait(?Send)]
impl SessionRpcTransport for ChangingTransport {
    /// The current link negotiated envelope v2.
    fn has_negotiated_capability(&self, name: &str) -> bool {
        name == MESSAGE_ENVELOPE_V2
    }
    /// Signals admission so the fixture can rotate identity during the storage await.
    fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
        let current = self.current.lock().unwrap().clone();
        self.observed.notify_one();
        Some(current)
    }
    /// The operation must await a server acknowledgement.
    async fn call(&self, _method: i32, _payload: Vec<u8>) -> mp_sdk_core::errors::Result<i64> {
        panic!("response required")
    }
    /// A call here after rotation would be an observable wrong-account side effect.
    async fn call_with_response(
        &self,
        _method: i32,
        _payload: Vec<u8>,
    ) -> mp_sdk_core::errors::Result<Vec<u8>> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(MessagesCreateChatResponse {
            conversation: Some(reference()),
            replayed: Some(false),
            ..Default::default()
        }
        .encode_to_vec())
    }
}

/// Identity must be rechecked after asynchronous storage admission, before the original bytes leave the device.
#[test]
fn should_not_send_an_old_accounts_group_if_identity_changes_while_waiting_for_storage() {
    let storage_runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    verify_identity_rotation_during_storage_admission(storage_runtime.handle());
}

/// Drives the dispatch independently of the single blocking thread held by the storage fixture.
#[tokio::main(flavor = "current_thread")]
async fn verify_identity_rotation_during_storage_admission(
    storage_runtime: &tokio::runtime::Handle,
) {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("groups.sqlite");
    let operation = Uuid::from_u128(49);
    let store = NativeGroupOperations::open(&path, scope(), storage_runtime.clone()).unwrap();
    store
        .queue(operation, "旧账号的群", &[9007199254740994])
        .await
        .unwrap();
    let transport = ChangingTransport {
        current: Mutex::new(scope()),
        observed: tokio::sync::Notify::new(),
        calls: AtomicUsize::new(0),
    };
    let (entered, ready) = tokio::sync::oneshot::channel();
    let (release, hold) = std::sync::mpsc::channel();
    let occupied = storage_runtime.spawn_blocking(move || {
        entered.send(()).unwrap();
        hold.recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
    });
    ready.await.unwrap();

    let dispatch = store.dispatch_next(&transport);
    tokio::pin!(dispatch);
    tokio::select! {
        result = &mut dispatch => panic!("storage executor must remain occupied: {result:?}"),
        () = transport.observed.notified() => {}
    }
    *transport.current.lock().unwrap() = EnvelopeSyncScope {
        account_ref: "acct_9007199254740994".into(),
        ..scope()
    };
    release.send(()).unwrap();
    occupied.await.unwrap();

    assert!(matches!(
        dispatch.await,
        Err(mp_sdk_core::SdkError::AuthenticationError(_))
    ));
    assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        store.status(operation).await.unwrap(),
        Some(GroupCreationStatus::Queued)
    );
}

/// Separates request dispatch from acknowledgement delivery so identity rotation is deterministic.
struct DelayedReplyTransport {
    current: Mutex<EnvelopeSyncScope>,
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
    requests: Mutex<Vec<Vec<u8>>>,
}
#[async_trait(?Send)]
impl SessionRpcTransport for DelayedReplyTransport {
    /// Reports the currently verified connection identity.
    fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
        Some(self.current.lock().unwrap().clone())
    }
    /// Uses a negotiated v2 connection throughout the account rotation fixture.
    fn has_negotiated_capability(&self, name: &str) -> bool {
        name == MESSAGE_ENVELOPE_V2
    }
    /// Correlation-only calls do not confirm group creation.
    async fn call(&self, _method: i32, _payload: Vec<u8>) -> mp_sdk_core::errors::Result<i64> {
        panic!("response required")
    }
    /// Holds a reply until the fixture explicitly releases the server boundary.
    async fn call_with_response(
        &self,
        _method: i32,
        payload: Vec<u8>,
    ) -> mp_sdk_core::errors::Result<Vec<u8>> {
        let replayed = {
            let mut calls = self.requests.lock().unwrap();
            calls.push(payload);
            calls.len() > 1
        };
        self.entered.notify_one();
        self.release.notified().await;
        Ok(MessagesCreateChatResponse {
            conversation: Some(reference()),
            replayed: Some(replayed),
            ..Default::default()
        }
        .encode_to_vec())
    }
}

/// An old connection's delayed acknowledgement cannot settle an operation after its identity was replaced.
#[tokio::test]
async fn should_keep_a_late_group_ack_unknown_after_identity_changes_until_the_original_account_returns(
) {
    // given
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("groups.sqlite");
    let operation = Uuid::from_u128(50);
    let store =
        NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    store
        .queue(operation, "延迟确认", &[9007199254740994])
        .await
        .unwrap();
    let transport = DelayedReplyTransport {
        current: Mutex::new(scope()),
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
        requests: Mutex::new(Vec::new()),
    };
    // when
    let dispatch = store.dispatch_next(&transport);
    tokio::pin!(dispatch);
    tokio::select! {result=&mut dispatch=>panic!("acknowledgement must remain held: {result:?}"),()=transport.entered.notified()=>{}}
    *transport.current.lock().unwrap() = EnvelopeSyncScope {
        account_ref: "acct_9007199254740994".into(),
        ..scope()
    };
    transport.release.notify_one();
    // then
    assert!(matches!(
        dispatch.await,
        Err(mp_sdk_core::SdkError::AuthenticationError(_))
    ));
    assert_eq!(
        store.status(operation).await.unwrap(),
        Some(GroupCreationStatus::Queued)
    );
    *transport.current.lock().unwrap() = scope();
    transport.release.notify_one();
    assert!(store.dispatch_next(&transport).await.unwrap());
    assert_eq!(
        store.status(operation).await.unwrap(),
        Some(GroupCreationStatus::Created(reference()))
    );
    let calls = transport.requests.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0], calls[1]);
}

/// A local commit failure after a valid server acknowledgement must retain uncertainty and the original bytes.
#[tokio::test]
async fn should_retry_the_same_group_after_local_outcome_persistence_fails() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // given
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("groups.sqlite");
    let operation = Uuid::from_u128(51);
    let store =
        NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    store
        .queue(operation, "本地确认保存失败", &[9007199254740994])
        .await
        .unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    let original: Vec<u8> = db
        .query_row(
            "SELECT request FROM im_group_operations WHERE operation_id=?1",
            [operation.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    db.execute_batch("CREATE TRIGGER group_receipt_fixture_failure BEFORE UPDATE OF result ON im_group_operations WHEN NEW.result IS NOT NULL BEGIN SELECT RAISE(ABORT,'private_group_sql_detail_7391'); END;").unwrap();
    let transport = ReplyTransport {
        replies: Mutex::new(
            [
                Ok(MessagesCreateChatResponse {
                    conversation: Some(reference()),
                    replayed: Some(false),
                    ..Default::default()
                }
                .encode_to_vec()),
                Ok(MessagesCreateChatResponse {
                    conversation: Some(reference()),
                    replayed: Some(true),
                    ..Default::default()
                }
                .encode_to_vec()),
            ]
            .into_iter()
            .collect(),
        ),
        calls: AtomicUsize::new(0),
    };
    // when
    let failed = store.dispatch_next(&transport).await;
    db.execute_batch("DROP TRIGGER group_receipt_fixture_failure")
        .unwrap();
    // then
    assert!(
        matches!(failed,Err(mp_sdk_core::SdkError::StorageError(message)) if message=="group operation storage unavailable")
    );
    assert_eq!(
        store.status(operation).await.unwrap(),
        Some(GroupCreationStatus::Queued)
    );
    let current: Vec<u8> = db
        .query_row(
            "SELECT request FROM im_group_operations WHERE operation_id=?1",
            [operation.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(current, original);
    drop(store);
    let reopened =
        NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    assert!(reopened.dispatch_next(&transport).await.unwrap());
    assert_eq!(
        reopened.status(operation).await.unwrap(),
        Some(GroupCreationStatus::Created(reference()))
    );
    assert_eq!(transport.calls.load(Ordering::SeqCst), 2);
}

/// Supplies a fixed verified identity for deterministic scope and precision checks.
fn scope() -> EnvelopeSyncScope {
    EnvelopeSyncScope {
        app_id: 901,
        account_ref: "acct_9007199254740993".into(),
        device_ref: "device_group_fixture".into(),
    }
}

/// Observes the storage boundary independently before acknowledging the first network request.
struct RecordingTransport {
    path: PathBuf,
    operation: Uuid,
    calls: Mutex<Vec<Vec<u8>>>,
}
#[async_trait(?Send)]
impl SessionRpcTransport for RecordingTransport {
    /// Identifies the actually negotiated message envelope capability.
    fn has_negotiated_capability(&self, name: &str) -> bool {
        name == MESSAGE_ENVELOPE_V2
    }
    /// Exposes the synthetic server-bound identity rather than data from a request.
    fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
        Some(scope())
    }
    /// A transport correlation ID must never be treated as a committed group outcome.
    async fn call(&self, _method: i32, _payload: Vec<u8>) -> mp_sdk_core::errors::Result<i64> {
        panic!("group creation must await its actual response")
    }
    /// Reads a second SQLite connection to prove commit precedes dispatch, then returns a full-width reference.
    async fn call_with_response(
        &self,
        method: i32,
        payload: Vec<u8>,
    ) -> mp_sdk_core::errors::Result<Vec<u8>> {
        assert_eq!(method, ApiMethodId::ApiMessagesCreatechat as i32);
        let db = rusqlite::Connection::open(&self.path).unwrap();
        let committed: Vec<u8> = db
            .query_row(
                "SELECT request FROM im_group_operations WHERE operation_id=?1",
                [self.operation.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            committed, payload,
            "the exact request must commit before network dispatch"
        );
        let request = MessagesCreateChatRequest::decode(payload.as_slice()).unwrap();
        assert_eq!(request.operation_id, Some(self.operation.to_string()));
        assert_eq!(request.title, "稳定群");
        assert_eq!(request.users.len(), 1);
        assert!(
            matches!(&request.users[0].kind,Some(im_protocol::protocol::input_user::Kind::InputUser(user)) if user.user_id==9007199254740994 && user.app_id==Some(901))
        );
        self.calls.lock().unwrap().push(payload);
        Ok(MessagesCreateChatResponse {
            conversation: Some(reference()),
            replayed: Some(false),
            ..Default::default()
        }
        .encode_to_vec())
    }
}

/// Canonical group IDs retain all bits beyond JavaScript's safe integer boundary.
fn reference() -> ConversationRef {
    ConversationRef {
        kind: ConversationKind::Chat as i32,
        id: 9007199254740995,
        ..Default::default()
    }
}

/// Models only the external service boundary: commit once, lose its first acknowledgement, then replay.
struct LostAckTransport {
    request: Mutex<Option<Vec<u8>>>,
    calls: std::sync::atomic::AtomicUsize,
    commits: std::sync::atomic::AtomicUsize,
}

/// Supplies a controlled live identity and records any attempted external side effect.
struct ScopedTransport {
    current: Option<EnvelopeSyncScope>,
    negotiated: bool,
    calls: std::sync::atomic::AtomicUsize,
}

/// Supplies an ordered sequence of external replies for outcome classification contracts.
struct ReplyTransport {
    replies: Mutex<std::collections::VecDeque<mp_sdk_core::errors::Result<Vec<u8>>>>,
    calls: std::sync::atomic::AtomicUsize,
}
#[async_trait(?Send)]
impl SessionRpcTransport for ReplyTransport {
    /// Keeps the confirmed identity fixed while classifying service outcomes.
    fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
        Some(scope())
    }
    /// Admits only negotiated envelope v2 operations.
    fn has_negotiated_capability(&self, name: &str) -> bool {
        name == MESSAGE_ENVELOPE_V2
    }
    /// Correlation-only calls are never sufficient to persist a creation outcome.
    async fn call(&self, _method: i32, _payload: Vec<u8>) -> mp_sdk_core::errors::Result<i64> {
        panic!("response required")
    }
    /// Returns the next fixture reply and fails if a settled operation is sent again.
    async fn call_with_response(
        &self,
        method: i32,
        _payload: Vec<u8>,
    ) -> mp_sdk_core::errors::Result<Vec<u8>> {
        assert_eq!(method, ApiMethodId::ApiMessagesCreatechat as i32);
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("no settled operation may be dispatched again")
    }
}

/// Permanent denials remain durable and release the next queued operation without changing their original body.
#[tokio::test]
async fn should_retain_a_terminal_group_denial_and_advance_other_operations() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // given
    for code in [400, 403, 404, 409, 413, 422, 501] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("groups.sqlite");
        let store =
            NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
        let denied = Uuid::from_u128(45);
        let next = Uuid::from_u128(46);
        store
            .queue(denied, "无法提交", &[9007199254740994])
            .await
            .unwrap();
        store
            .queue(next, "后续独立操作", &[9007199254740995])
            .await
            .unwrap();
        let transport = ReplyTransport {
            replies: Mutex::new(
                [
                    Err(mp_sdk_core::errors::SdkError::Api {
                        code,
                        message: "synthetic terminal rejection".into(),
                    }),
                    Ok(MessagesCreateChatResponse {
                        conversation: Some(reference()),
                        replayed: Some(false),
                        ..Default::default()
                    }
                    .encode_to_vec()),
                ]
                .into_iter()
                .collect(),
            ),
            calls: AtomicUsize::new(0),
        };
        // when
        assert!(
            store.dispatch_next(&transport).await.unwrap(),
            "code {code} should settle rather than block the queue"
        );
        // then
        assert_eq!(
            store.status(denied).await.unwrap(),
            Some(GroupCreationStatus::Rejected { code })
        );
        assert!(store.dispatch_next(&transport).await.unwrap());
        assert_eq!(
            store.status(next).await.unwrap(),
            Some(GroupCreationStatus::Created(reference()))
        );
        drop(store);
        let reopened =
            NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
        assert_eq!(
            reopened.status(denied).await.unwrap(),
            Some(GroupCreationStatus::Rejected { code })
        );
        assert!(!reopened.dispatch_next(&transport).await.unwrap());
        assert_eq!(transport.calls.load(Ordering::SeqCst), 2);
        let db = rusqlite::Connection::open(&path).unwrap();
        let stored: (Option<Vec<u8>>, Option<i32>, Vec<u8>) = db
            .query_row(
                "SELECT result,rejection,request FROM im_group_operations WHERE operation_id=?1",
                [denied.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!((stored.0, stored.1), (None, Some(code)));
        assert!(!stored.2.is_empty());
    }
}

/// Auth renewal, baseline, deadline, rate-limit and service failures keep the original request recoverable.
#[tokio::test]
async fn should_keep_transient_group_failures_queued_and_retry_the_same_operation_after_reopening()
{
    use std::sync::atomic::{AtomicUsize, Ordering};
    // given
    for code in [401, 408, 428, 429, 500, 502, 503, 504] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("groups.sqlite");
        let operation = Uuid::from_u128(47);
        let store =
            NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
        store
            .queue(operation, "保留未知结果", &[9007199254740994])
            .await
            .unwrap();
        let db = rusqlite::Connection::open(&path).unwrap();
        let original: Vec<u8> = db
            .query_row(
                "SELECT request FROM im_group_operations WHERE operation_id=?1",
                [operation.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        let transport = ReplyTransport {
            replies: Mutex::new(
                [
                    Err(mp_sdk_core::errors::SdkError::Api {
                        code,
                        message: "synthetic transient failure".into(),
                    }),
                    Ok(MessagesCreateChatResponse {
                        conversation: Some(reference()),
                        replayed: Some(true),
                        ..Default::default()
                    }
                    .encode_to_vec()),
                ]
                .into_iter()
                .collect(),
            ),
            calls: AtomicUsize::new(0),
        };
        // when
        assert!(
            matches!(store.dispatch_next(&transport).await,Err(mp_sdk_core::SdkError::Api {code:actual,..}) if actual==code),
            "transient {code}"
        );
        // then
        assert_eq!(
            store.status(operation).await.unwrap(),
            Some(GroupCreationStatus::Queued)
        );
        let current: Vec<u8> = db
            .query_row(
                "SELECT request FROM im_group_operations WHERE operation_id=?1",
                [operation.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(current, original);
        drop(store);
        let reopened =
            NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
        assert!(reopened.dispatch_next(&transport).await.unwrap());
        assert_eq!(
            reopened.status(operation).await.unwrap(),
            Some(GroupCreationStatus::Created(reference()))
        );
        assert_eq!(transport.calls.load(Ordering::SeqCst), 2);
    }
}
#[async_trait(?Send)]
impl SessionRpcTransport for ScopedTransport {
    /// Selects only the capability actually supplied by the fixture.
    fn has_negotiated_capability(&self, name: &str) -> bool {
        self.negotiated && name == MESSAGE_ENVELOPE_V2
    }
    /// Returns the current server-bound identity, including its deliberate absence.
    fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
        self.current.clone()
    }
    /// Correlation-only calls are forbidden for stable creation.
    async fn call(&self, _method: i32, _payload: Vec<u8>) -> mp_sdk_core::errors::Result<i64> {
        panic!("response required")
    }
    /// Records a request only when the SDK has admitted a matching identity.
    async fn call_with_response(
        &self,
        method: i32,
        _payload: Vec<u8>,
    ) -> mp_sdk_core::errors::Result<Vec<u8>> {
        assert_eq!(method, ApiMethodId::ApiMessagesCreatechat as i32);
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(MessagesCreateChatResponse {
            conversation: Some(reference()),
            replayed: Some(false),
            ..Default::default()
        }
        .encode_to_vec())
    }
}

/// Even a shared file cannot expose or dispatch another application/account/device's stable operations.
#[tokio::test]
async fn should_isolate_group_records_and_refuse_dispatch_after_the_verified_transport_scope_changes(
) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // given
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("groups.sqlite");
    let operation = Uuid::from_u128(44);
    let original =
        NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    original
        .queue(operation, "原账号", &[9007199254740994])
        .await
        .unwrap();
    let candidates = [
        EnvelopeSyncScope {
            account_ref: "acct_9007199254740994".into(),
            ..scope()
        },
        EnvelopeSyncScope {
            app_id: 902,
            ..scope()
        },
        EnvelopeSyncScope {
            device_ref: "other_verified_device".into(),
            ..scope()
        },
    ];
    // when / then
    for candidate in candidates {
        let other = NativeGroupOperations::open(
            &path,
            candidate.clone(),
            tokio::runtime::Handle::current(),
        )
        .unwrap();
        assert_eq!(other.status(operation).await.unwrap(), None);
        other
            .queue(operation, "另一个作用域", &[9007199254740995])
            .await
            .unwrap();
        let transport = ScopedTransport {
            current: Some(candidate),
            negotiated: true,
            calls: AtomicUsize::new(0),
        };
        assert!(matches!(
            original.dispatch_next(&transport).await,
            Err(mp_sdk_core::SdkError::AuthenticationError(_))
        ));
        assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
        assert!(other.dispatch_next(&transport).await.unwrap());
        assert_eq!(
            other.status(operation).await.unwrap(),
            Some(GroupCreationStatus::Created(reference()))
        );
        assert_eq!(
            original.status(operation).await.unwrap(),
            Some(GroupCreationStatus::Queued)
        );
    }
    for (current, negotiated) in [(None, true), (Some(scope()), false)] {
        let transport = ScopedTransport {
            current,
            negotiated,
            calls: AtomicUsize::new(0),
        };
        assert!(matches!(
            original.dispatch_next(&transport).await,
            Err(mp_sdk_core::SdkError::AuthenticationError(_))
        ));
        assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
    }
}
#[async_trait(?Send)]
impl SessionRpcTransport for LostAckTransport {
    /// Uses the same verified account/device for the reconnection fixture.
    fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
        Some(scope())
    }
    /// Marks envelope v2 as actually selected by this boundary fixture.
    fn has_negotiated_capability(&self, name: &str) -> bool {
        name == MESSAGE_ENVELOPE_V2
    }
    /// Correlation-only submission cannot resolve a durable operation.
    async fn call(&self, _method: i32, _payload: Vec<u8>) -> mp_sdk_core::errors::Result<i64> {
        panic!("response required")
    }
    /// Keeps the first request as the external operation identity when its acknowledgement disappears.
    async fn call_with_response(
        &self,
        method: i32,
        payload: Vec<u8>,
    ) -> mp_sdk_core::errors::Result<Vec<u8>> {
        use std::sync::atomic::Ordering;
        assert_eq!(method, ApiMethodId::ApiMessagesCreatechat as i32);
        self.calls.fetch_add(1, Ordering::SeqCst);
        let mut stored = self.request.lock().unwrap();
        if let Some(original) = stored.as_ref() {
            assert_eq!(
                original, &payload,
                "reconnect must replay the exact original operation bytes"
            );
            Ok(MessagesCreateChatResponse {
                conversation: Some(reference()),
                replayed: Some(true),
                ..Default::default()
            }
            .encode_to_vec())
        } else {
            *stored = Some(payload);
            self.commits.fetch_add(1, Ordering::SeqCst);
            Err(mp_sdk_core::errors::SdkError::Network(
                "fixture lost acknowledgement".into(),
            ))
        }
    }
}

/// Reopening after an unknown acknowledgement must recover the original operation and its canonical group.
#[tokio::test]
async fn should_replay_original_group_bytes_after_a_lost_ack_and_reopen_without_creating_another_operation(
) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // given
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("groups.sqlite");
    let operation = Uuid::from_u128(43);
    let transport = LostAckTransport {
        request: Mutex::new(None),
        calls: AtomicUsize::new(0),
        commits: AtomicUsize::new(0),
    };
    let store =
        NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    store
        .queue(operation, "确认未知仍是原群", &[9007199254740994])
        .await
        .unwrap();
    // when
    assert!(matches!(
        store.dispatch_next(&transport).await,
        Err(mp_sdk_core::SdkError::NetworkError(_))
    ));
    // then
    assert_eq!(
        store.status(operation).await.unwrap(),
        Some(GroupCreationStatus::Queued)
    );
    drop(store);
    let reopened =
        NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    assert_eq!(
        reopened.status(operation).await.unwrap(),
        Some(GroupCreationStatus::Queued)
    );
    assert!(reopened.dispatch_next(&transport).await.unwrap());
    assert_eq!(
        reopened.status(operation).await.unwrap(),
        Some(GroupCreationStatus::Created(reference()))
    );
    assert!(!reopened.dispatch_next(&transport).await.unwrap());
    assert_eq!(transport.calls.load(Ordering::SeqCst), 2);
    assert_eq!(transport.commits.load(Ordering::SeqCst), 1);
}

/// Normalized retries reuse one immutable row, while content changes cannot replace its pending request.
#[tokio::test]
async fn should_reuse_identical_group_operations_and_reject_changed_content_without_overwriting() {
    use mp_sdk_core::SdkError;
    // given
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("groups.sqlite");
    let store =
        NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    let operation = Uuid::from_u128(42);
    store
        .queue(
            operation,
            " 稳定群 ",
            &[
                9007199254740995,
                9007199254740993,
                9007199254740994,
                9007199254740994,
            ],
        )
        .await
        .unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    let original: Vec<u8> = db
        .query_row(
            "SELECT request FROM im_group_operations WHERE operation_id=?1",
            [operation.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    // when
    store
        .queue(operation, "稳定群", &[9007199254740994, 9007199254740995])
        .await
        .unwrap();
    // then
    for (title, users) in [
        ("另一个群", vec![9007199254740994, 9007199254740995]),
        ("稳定群", vec![9007199254740994]),
    ] {
        assert!(
            matches!(store.queue(operation,title,&users).await,Err(SdkError::Api {code:409,message}) if message=="GROUP_CREATE_REQUEST_CONFLICT")
        );
    }
    let (count, current): (i64, Vec<u8>) = db
        .query_row(
            "SELECT count(*),request FROM im_group_operations WHERE operation_id=?1",
            [operation.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(current, original);
    assert_eq!(
        store.status(operation).await.unwrap(),
        Some(GroupCreationStatus::Queued)
    );
}

/// An acknowledged operation survives process-local handles and never equates enqueue with remote success.
#[tokio::test]
async fn should_commit_a_stable_group_request_before_dispatch_and_retain_its_reference_after_reopening(
) {
    // given
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("groups.sqlite");
    let operation = Uuid::parse_str("018f20d5-f600-7000-8000-000000000042").unwrap();
    let store =
        NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    let transport = RecordingTransport {
        path: path.clone(),
        operation,
        calls: Mutex::new(Vec::new()),
    };
    // when
    store
        .queue(operation, " 稳定群 ", &[9007199254740994])
        .await
        .unwrap();
    // then
    assert_eq!(
        store.status(operation).await.unwrap(),
        Some(GroupCreationStatus::Queued)
    );
    assert!(transport.calls.lock().unwrap().is_empty());
    assert!(store.dispatch_next(&transport).await.unwrap());
    assert_eq!(
        store.status(operation).await.unwrap(),
        Some(GroupCreationStatus::Created(reference()))
    );
    drop(store);
    let reopened =
        NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    assert_eq!(
        reopened.status(operation).await.unwrap(),
        Some(GroupCreationStatus::Created(reference()))
    );
    assert!(!reopened.dispatch_next(&transport).await.unwrap());
    assert_eq!(transport.calls.lock().unwrap().len(), 1);
}

/// Verifies immutable bytes on a second SQLite connection before sending or replaying.
struct InvitationReplayTransport {
    path: PathBuf,
    operation: Uuid,
    calls: Mutex<Vec<Vec<u8>>>,
}

#[async_trait(?Send)]
impl SessionRpcTransport for InvitationReplayTransport {
    /// Reports the negotiated v2 capability of this fixture link.
    fn has_negotiated_capability(&self, name: &str) -> bool {
        name == MESSAGE_ENVELOPE_V2
    }

    /// Returns the scoped synthetic account used by the persisted operation.
    fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
        Some(scope())
    }

    /// Correlation-only transport replies are insufficient for invitations.
    async fn call(&self, _method: i32, _payload: Vec<u8>) -> mp_sdk_core::errors::Result<i64> {
        panic!("invitation must await its actual response")
    }

    /// Drops the initial receipt and accepts only the committed original request on retry.
    async fn call_with_response(
        &self,
        method: i32,
        bytes: Vec<u8>,
    ) -> mp_sdk_core::errors::Result<Vec<u8>> {
        use im_protocol::protocol::{
            input_user, MessagesAddChatUserRequest, MessagesAddChatUserResponse,
        };
        assert_eq!(method, ApiMethodId::ApiMessagesAddchatuser as i32);
        let db = rusqlite::Connection::open(&self.path).unwrap();
        let persisted: Vec<u8> = db
            .query_row(
                "SELECT request FROM im_group_operations WHERE operation_id=?1",
                [self.operation.to_string()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(persisted, bytes);
        let request = MessagesAddChatUserRequest::decode(bytes.as_slice()).unwrap();
        assert_eq!(request.operation_id, Some(self.operation.to_string()));
        assert_eq!(request.chat_id, reference().id);
        assert_eq!(request.fwd_limit, 0);
        assert!(
            matches!(request.user_id.unwrap().kind,Some(input_user::Kind::InputUser(user))
            if user.user_id == 9007199254740997 && user.app_id == Some(901))
        );
        let mut calls = self.calls.lock().unwrap();
        calls.push(bytes);
        if calls.len() == 1 {
            return Err(mp_sdk_core::errors::SdkError::Network(
                "fixture lost invitation acknowledgement".into(),
            ));
        }
        assert_eq!(calls[0], calls[1]);
        Ok(MessagesAddChatUserResponse {
            conversation: Some(reference()),
            changed: Some(true),
            replayed: Some(true),
            member_revision: Some(9007199254740999),
            ..Default::default()
        }
        .encode_to_vec())
    }
}

/// Keeps one invitation through a lost confirmation, a reopened store and a full-width receipt.
#[tokio::test]
async fn should_replay_the_original_invitation_after_unknown_ack_and_store_reopen() {
    use mp_sdk_core::im::group_operations::GroupInvitationStatus;
    // given
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("groups.sqlite");
    let operation = Uuid::from_u128(232);
    let transport = InvitationReplayTransport {
        path: path.clone(),
        operation,
        calls: Mutex::new(vec![]),
    };
    let open =
        || NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    let store = open();
    store
        .queue_invitation(operation, reference().id, 9007199254740997)
        .await
        .unwrap();
    assert_eq!(
        store.invitation_status(operation).await.unwrap(),
        Some(GroupInvitationStatus::Queued)
    );
    assert_eq!(store.status(operation).await.unwrap(), None);
    assert!(matches!(
        store.dispatch_next(&transport).await,
        Err(mp_sdk_core::SdkError::NetworkError(_))
    ));
    assert_eq!(
        store.invitation_status(operation).await.unwrap(),
        Some(GroupInvitationStatus::Queued)
    );
    drop(store);

    // when
    let reopened = open();
    assert!(reopened.dispatch_next(&transport).await.unwrap());

    // then
    assert_eq!(
        reopened.invitation_status(operation).await.unwrap(),
        Some(GroupInvitationStatus::Completed {
            conversation: reference(),
            changed: true,
            member_revision: 9007199254740999,
        })
    );
    assert!(!reopened.dispatch_next(&transport).await.unwrap());
    assert_eq!(transport.calls.lock().unwrap().len(), 2);
}

/// Verifies that a stable removal reached SQLite before its first transmission and every retry.
struct RemovalReplayTransport {
    path: PathBuf,
    operation: Uuid,
    calls: Mutex<Vec<Vec<u8>>>,
}

#[async_trait(?Send)]
impl SessionRpcTransport for RemovalReplayTransport {
    /// Reports the verified fixture account.
    fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
        Some(scope())
    }

    /// Requires the same v2 dispatch used by other group operations.
    fn has_negotiated_capability(&self, name: &str) -> bool {
        name == MESSAGE_ENVELOPE_V2
    }

    /// A correlation ID alone cannot confirm removal.
    async fn call(&self, _method: i32, _bytes: Vec<u8>) -> mp_sdk_core::errors::Result<i64> {
        panic!("removal requires its receipt")
    }

    /// Drops the first acknowledgement, then returns the original committed version.
    async fn call_with_response(
        &self,
        method: i32,
        bytes: Vec<u8>,
    ) -> mp_sdk_core::errors::Result<Vec<u8>> {
        use im_protocol::protocol::{
            input_user, MessagesDeleteChatUserRequest, MessagesDeleteChatUserResponse,
        };
        assert_eq!(method, ApiMethodId::ApiMessagesDeletechatuser as i32);
        let db = rusqlite::Connection::open(&self.path).unwrap();
        let persisted: (Vec<u8>, i64) = db
            .query_row(
                "SELECT request,kind FROM im_group_operations WHERE operation_id=?1",
                [self.operation.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(persisted, (bytes.clone(), 2));
        let request = MessagesDeleteChatUserRequest::decode(bytes.as_slice()).unwrap();
        assert_eq!(request.operation_id, Some(self.operation.to_string()));
        assert_eq!(request.chat_id, reference().id);
        assert_eq!(request.revoke_history, None);
        assert!(matches!(
            request.user_id.unwrap().kind,
            Some(input_user::Kind::InputUser(user)) if user.user_id == 9007199254740997
                && user.app_id == Some(901)
        ));
        let mut calls = self.calls.lock().unwrap();
        calls.push(bytes);
        if calls.len() == 1 {
            return Err(mp_sdk_core::errors::SdkError::Network(
                "fixture lost removal acknowledgement".into(),
            ));
        }
        assert_eq!(calls[0], calls[1]);
        Ok(MessagesDeleteChatUserResponse {
            conversation: Some(reference()),
            changed: Some(true),
            replayed: Some(true),
            member_revision: Some(9007199254740999),
            ..Default::default()
        }
        .encode_to_vec())
    }
}

/// A transport failure and reopened SQLite store retain the exact removal until its receipt arrives.
#[tokio::test]
async fn should_replay_the_original_removal_after_unknown_ack_and_store_reopen() {
    use mp_sdk_core::im::group_operations::GroupRemovalStatus;

    // given
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("groups.sqlite");
    let operation = Uuid::from_u128(243);
    let transport = RemovalReplayTransport {
        path: path.clone(),
        operation,
        calls: Mutex::new(vec![]),
    };
    let open =
        || NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    let store = open();
    store
        .queue_removal(operation, reference().id, 9007199254740997)
        .await
        .unwrap();
    assert_eq!(
        store.removal_status(operation).await.unwrap(),
        Some(GroupRemovalStatus::Queued)
    );
    assert_eq!(store.invitation_status(operation).await.unwrap(), None);
    assert!(matches!(
        store.dispatch_next(&transport).await,
        Err(mp_sdk_core::SdkError::NetworkError(_))
    ));
    assert_eq!(
        store.removal_status(operation).await.unwrap(),
        Some(GroupRemovalStatus::Queued)
    );
    drop(store);

    // when
    let reopened = open();
    assert!(reopened.dispatch_next(&transport).await.unwrap());

    // then
    assert_eq!(
        reopened.removal_status(operation).await.unwrap(),
        Some(GroupRemovalStatus::Completed {
            conversation: reference(),
            changed: true,
            member_revision: 9007199254740999,
        })
    );
    assert!(!reopened.dispatch_next(&transport).await.unwrap());
    assert_eq!(transport.calls.lock().unwrap().len(), 2);
}

/// Verifies that the exact scoped role request was committed to the queue before every send.
struct RoleReplayTransport {
    path: PathBuf,
    operation: Uuid,
    calls: Mutex<Vec<Vec<u8>>>,
}

#[async_trait(?Send)]
impl SessionRpcTransport for RoleReplayTransport {
    /// Reports the authorized fixture scope.
    fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
        Some(scope())
    }

    /// Uses the negotiated mutation path.
    fn has_negotiated_capability(&self, name: &str) -> bool {
        name == MESSAGE_ENVELOPE_V2
    }

    /// A transport correlation ID cannot confirm a group role change.
    async fn call(&self, _method: i32, _bytes: Vec<u8>) -> mp_sdk_core::errors::Result<i64> {
        panic!("role change requires its receipt")
    }

    /// Loses the first confirmation and then returns an invalid and a valid replay receipt.
    async fn call_with_response(
        &self,
        method: i32,
        bytes: Vec<u8>,
    ) -> mp_sdk_core::errors::Result<Vec<u8>> {
        use im_protocol::protocol::{
            input_user, MessagesEditChatAdminRequest, MessagesEditChatAdminResponse,
        };
        assert_eq!(method, ApiMethodId::ApiMessagesEditchatadmin as i32);
        let stored = rusqlite::Connection::open(&self.path)
            .unwrap()
            .query_row(
                "SELECT request,kind FROM im_group_operations WHERE operation_id=?1",
                [self.operation.to_string()],
                |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, i64>(1)?)),
            )
            .unwrap();
        assert_eq!(stored, (bytes.clone(), 3));
        let request = MessagesEditChatAdminRequest::decode(bytes.as_slice()).unwrap();
        assert_eq!(request.operation_id, Some(self.operation.to_string()));
        assert_eq!(request.chat_id, reference().id);
        assert!(request.is_admin);
        assert!(matches!(
            request.user_id.unwrap().kind,
            Some(input_user::Kind::InputUser(user))
                if (user.user_id, user.app_id, user.access_hash) == (9007199254740997, Some(901), 0)
        ));
        let mut calls = self.calls.lock().unwrap();
        if let Some(original) = calls.first() {
            assert_eq!(original, &bytes);
        }
        calls.push(bytes);
        if calls.len() == 1 {
            return Err(mp_sdk_core::errors::SdkError::Network(
                "fixture lost admin change acknowledgement".into(),
            ));
        }
        Ok(MessagesEditChatAdminResponse {
            result: calls.len() == 3,
            conversation: Some(reference()),
            replayed: Some(true),
            changed: Some(true),
            member_revision: Some(9007199254740999),
        }
        .encode_to_vec())
    }
}

/// Upgrades a version-one queue and replays an admin change from a reopened store byte for byte.
#[tokio::test]
async fn should_upgrade_the_removal_queue_and_recover_the_original_admin_change_after_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("role.sqlite");
    let legacy = rusqlite::Connection::open(&path).unwrap();
    legacy
        .execute_batch(
            "CREATE TABLE im_group_operations_schema (
                singleton INTEGER PRIMARY KEY CHECK(singleton=1), version INTEGER NOT NULL
             );
             INSERT INTO im_group_operations_schema VALUES(1,1);
             CREATE TABLE im_group_operations (
                 enqueue_order INTEGER PRIMARY KEY,
                 scope TEXT NOT NULL, operation_id TEXT NOT NULL, request BLOB NOT NULL,
                 result BLOB, rejection INTEGER,
                 kind INTEGER NOT NULL DEFAULT 0 CHECK(kind IN (0,1,2)),
                 UNIQUE(scope,operation_id), CHECK(result IS NULL OR rejection IS NULL)
             );
             CREATE INDEX im_pending_group_operations ON im_group_operations(scope,enqueue_order)
                 WHERE result IS NULL AND rejection IS NULL;
             INSERT INTO im_group_operations VALUES
                 (7,'old-account','pending-removal',X'01',NULL,NULL,2),
                 (9,'old-account','confirmed-removal',X'02',X'03',NULL,2),
                 (11,'old-account','rejected-removal',X'04',NULL,403,2);",
        )
        .unwrap();
    drop(legacy);
    let operation = Uuid::from_u128(247);
    let transport = RoleReplayTransport {
        path: path.clone(),
        operation,
        calls: Mutex::new(vec![]),
    };
    let open =
        || NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    let store = open();

    // when
    store
        .queue_role_change(operation, reference().id, 9007199254740997, true)
        .await
        .unwrap();
    assert!(matches!(
        store
            .queue_role_change(operation, reference().id, 9007199254740997, false)
            .await,
        Err(mp_sdk_core::SdkError::Api { code: 409, .. })
    ));
    assert_eq!(store.removal_status(operation).await.unwrap(), None);
    assert!(matches!(
        store.dispatch_next(&transport).await,
        Err(mp_sdk_core::SdkError::NetworkError(_))
    ));
    drop(store);
    let reopened = open();
    assert!(matches!(
        reopened.dispatch_next(&transport).await,
        Err(mp_sdk_core::SdkError::SerializationError(_))
    ));
    assert_eq!(
        reopened.role_status(operation).await.unwrap(),
        Some(GroupInvitationStatus::Queued)
    );
    assert!(reopened.dispatch_next(&transport).await.unwrap());

    // then
    assert_eq!(
        reopened.role_status(operation).await.unwrap(),
        Some(GroupInvitationStatus::Completed {
            conversation: reference(),
            changed: true,
            member_revision: 9007199254740999,
        })
    );
    assert!(!reopened.dispatch_next(&transport).await.unwrap());
    let database = rusqlite::Connection::open(&path).unwrap();
    let retained: Vec<_> = database
        .prepare(
            "SELECT enqueue_order,hex(request),hex(result),rejection,kind FROM im_group_operations
                  WHERE scope='old-account' ORDER BY enqueue_order",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        retained,
        [
            (7, "01".into(), "".into(), None, 2),
            (9, "02".into(), "03".into(), None, 2),
            (11, "04".into(), "".into(), Some(403), 2)
        ]
    );
    assert_eq!(
        database
            .query_row(
                "SELECT version FROM im_group_operations_schema",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
}

/// Migrates the previous two-kind SQLite format without rewriting retained requests or outcomes.
#[tokio::test]
async fn should_preserve_legacy_invitation_queue_and_its_fifo_when_enabling_removal() {
    use mp_sdk_core::im::group_operations::GroupRemovalStatus;

    // given: the exact pre-removal table shape with settled and pending rows.
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("legacy.sqlite");
    let legacy = rusqlite::Connection::open(&path).unwrap();
    legacy
        .execute_batch(
            "CREATE TABLE im_group_operations (
                 enqueue_order INTEGER PRIMARY KEY,
                 scope TEXT NOT NULL, operation_id TEXT NOT NULL, request BLOB NOT NULL,
                 result BLOB, rejection INTEGER,
                 kind INTEGER NOT NULL DEFAULT 0 CHECK(kind IN (0,1)),
                 UNIQUE(scope,operation_id), CHECK(result IS NULL OR rejection IS NULL)
             );
             CREATE INDEX im_pending_group_operations ON im_group_operations(scope,enqueue_order)
                 WHERE result IS NULL AND rejection IS NULL;
             INSERT INTO im_group_operations VALUES
                 (3,'legacy','create',X'01',X'02',NULL,0),
                 (7,'legacy','queued-invitation',X'03',NULL,NULL,1),
                 (8,'legacy','denied-invitation',X'04',NULL,403,1);",
        )
        .unwrap();
    drop(legacy);

    // when: the first removal is saved in the newly upgraded queue.
    let store =
        NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    let remove = Uuid::from_u128(245);
    store
        .queue_removal(remove, reference().id, 9007199254740997)
        .await
        .unwrap();

    // then: migration preserved old bytes, operation kinds and original queue positions.
    type StoredRow = (i64, String, String, String, Option<i64>, i64);
    let upgraded = rusqlite::Connection::open(&path).unwrap();
    let actual: Vec<StoredRow> = upgraded
        .prepare(
            "SELECT enqueue_order,operation_id,hex(request),hex(result),rejection,kind
             FROM im_group_operations WHERE scope='legacy' ORDER BY enqueue_order",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        actual,
        [
            (3, "create".into(), "01".into(), "02".into(), None, 0),
            (
                7,
                "queued-invitation".into(),
                "03".into(),
                "".into(),
                None,
                1
            ),
            (
                8,
                "denied-invitation".into(),
                "04".into(),
                "".into(),
                Some(403),
                1
            ),
        ]
    );
    let removal_order = upgraded
        .query_row(
            "SELECT enqueue_order FROM im_group_operations WHERE operation_id=?1 AND kind=2",
            [remove.to_string()],
            |row| row.get::<_, i64>(0),
        )
        .unwrap();
    assert_eq!(removal_order, 9);
    assert_eq!(
        store.removal_status(remove).await.unwrap(),
        Some(GroupRemovalStatus::Queued)
    );
}

/// Upgrading a legacy queue preserves both pending creates and their original business keys.
#[tokio::test]
async fn should_upgrade_the_legacy_creation_store_without_reclassifying_its_existing_operations() {
    use mp_sdk_core::im::group_operations::GroupInvitationStatus;
    // given
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("legacy-groups.sqlite");
    let operation = Uuid::from_u128(233);
    let member = 9007199254740994;
    let open =
        || NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    let store = open();
    store.queue(operation, "稳定群", &[member]).await.unwrap();
    drop(store);
    let legacy = rusqlite::Connection::open(&path).unwrap();
    legacy
        .execute_batch(
            "ALTER TABLE im_group_operations DROP COLUMN kind;
             DROP TABLE im_group_operations_schema;",
        )
        .unwrap();
    drop(legacy);

    // when
    let store = open();

    // then
    assert_eq!(
        store.status(operation).await.unwrap(),
        Some(GroupCreationStatus::Queued)
    );
    assert_eq!(store.invitation_status(operation).await.unwrap(), None);
    assert!(
        matches!(store.queue_invitation(operation, reference().id, member).await,
        Err(mp_sdk_core::SdkError::Api { code: 409, message }) if message == "GROUP_MEMBER_REQUEST_CONFLICT")
    );
    let transport = RecordingTransport {
        path: path.clone(),
        operation,
        calls: Mutex::new(vec![]),
    };
    assert!(store.dispatch_next(&transport).await.unwrap());
    assert_eq!(
        store.status(operation).await.unwrap(),
        Some(GroupCreationStatus::Created(reference()))
    );
    let invitation = Uuid::from_u128(234);
    store
        .queue_invitation(invitation, reference().id, member)
        .await
        .unwrap();
    store
        .queue_invitation(invitation, reference().id, member)
        .await
        .unwrap();
    assert!(
        matches!(store.queue_invitation(invitation, reference().id + 1, member).await,
        Err(mp_sdk_core::SdkError::Api { code: 409, message }) if message == "GROUP_MEMBER_REQUEST_CONFLICT")
    );
    assert!(matches!(
        store.queue(invitation, "稳定群", &[member]).await,
        Err(mp_sdk_core::SdkError::Api { code: 409, .. })
    ));
    assert_eq!(
        store.invitation_status(invitation).await.unwrap(),
        Some(GroupInvitationStatus::Queued)
    );
    assert_eq!(store.status(invitation).await.unwrap(), None);
    let upgraded = rusqlite::Connection::open(path).unwrap();
    let count = upgraded
        .query_row("SELECT count(*) FROM im_group_operations", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap();
    assert_eq!(count, 2);
}

/// A malformed, unbound or incomplete invitation receipt leaves the original request replayable.
#[tokio::test]
async fn should_keep_an_invitation_queued_until_its_exact_group_and_explicit_outcome_are_confirmed()
{
    use im_protocol::protocol::MessagesAddChatUserResponse;
    use mp_sdk_core::im::group_operations::GroupInvitationStatus;
    struct InvitationReplies(Mutex<std::collections::VecDeque<Vec<u8>>>);
    #[async_trait(?Send)]
    impl SessionRpcTransport for InvitationReplies {
        /// Direct invitation receipts require negotiated Wire2.
        fn has_negotiated_capability(&self, name: &str) -> bool {
            name == MESSAGE_ENVELOPE_V2
        }
        /// The fixture keeps the authenticated scope unchanged.
        fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
            Some(scope())
        }
        /// A correlation ID cannot settle an invitation.
        async fn call(&self, _method: i32, _payload: Vec<u8>) -> mp_sdk_core::errors::Result<i64> {
            panic!("invitation requires a receipt")
        }
        /// Supplies only the externally observed reply.
        async fn call_with_response(
            &self,
            method: i32,
            _payload: Vec<u8>,
        ) -> mp_sdk_core::errors::Result<Vec<u8>> {
            assert_eq!(method, ApiMethodId::ApiMessagesAddchatuser as i32);
            Ok(self.0.lock().unwrap().pop_front().unwrap())
        }
    }

    // given
    let valid = MessagesAddChatUserResponse {
        conversation: Some(reference()),
        replayed: Some(false),
        changed: Some(false),
        member_revision: Some(0),
        ..Default::default()
    };
    let wrong = ConversationRef {
        id: reference().id + 1,
        ..reference()
    };
    let malformed = [
        vec![0xff],
        vec![],
        MessagesAddChatUserResponse {
            conversation: Some(wrong),
            ..valid.clone()
        }
        .encode_to_vec(),
        MessagesAddChatUserResponse {
            conversation: Some(ConversationRef {
                user_hi: 1,
                ..reference()
            }),
            ..valid.clone()
        }
        .encode_to_vec(),
        MessagesAddChatUserResponse {
            replayed: None,
            ..valid.clone()
        }
        .encode_to_vec(),
        MessagesAddChatUserResponse {
            changed: None,
            ..valid.clone()
        }
        .encode_to_vec(),
        MessagesAddChatUserResponse {
            member_revision: None,
            ..valid.clone()
        }
        .encode_to_vec(),
        MessagesAddChatUserResponse {
            member_revision: Some(-1),
            ..valid.clone()
        }
        .encode_to_vec(),
    ];
    let total = malformed.len();
    let transport = InvitationReplies(Mutex::new(
        malformed
            .into_iter()
            .chain([valid.encode_to_vec()])
            .collect(),
    ));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("invite-receipt.sqlite");
    let store =
        NativeGroupOperations::open(&path, scope(), tokio::runtime::Handle::current()).unwrap();
    let id = Uuid::from_u128(235);
    store
        .queue_invitation(id, reference().id, 9007199254740997)
        .await
        .unwrap();
    // when / then
    for _ in 0..total {
        assert!(matches!(store.dispatch_next(&transport).await,
            Err(mp_sdk_core::SdkError::SerializationError(reason)) if reason=="invalid stable group invitation receipt"));
        assert_eq!(
            store.invitation_status(id).await.unwrap(),
            Some(GroupInvitationStatus::Queued)
        );
    }
    assert!(store.dispatch_next(&transport).await.unwrap());
    assert_eq!(
        store.invitation_status(id).await.unwrap(),
        Some(GroupInvitationStatus::Completed {
            conversation: reference(),
            changed: false,
            member_revision: 0,
        })
    );
    assert!(!store.dispatch_next(&transport).await.unwrap());
}
