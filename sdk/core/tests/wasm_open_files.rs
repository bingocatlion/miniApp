//! Browser checkpoint recovery using the core IndexedDB backend without IM.

#![cfg(all(target_arch = "wasm32", feature = "file"))]

use bytes::Bytes;
use js_sys::Function;
use mp_sdk_core::{
    open_files::{OpenFileClient, OpenFileUploadCheckpoint},
    storage::{StorageBackend, StorageFactory},
    SdkResult,
};
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

const ISSUER: &str = "https://upload-checkpoint.fixture.test";
const FILE: &str = "mp_file_01K99YKXYVF3ER0CQ2VP4SH0ZZ";
const CHECKPOINT: &str = "open-upload-checkpoint";

#[wasm_bindgen(inline_js = r#"
export function installOpenFileFixture(file, session) {
    const original = globalThis.fetch;
    let step = 0;
    globalThis.fetch = async function (request, ...options) {
        const url = new URL(request.url);
        if (!url.hostname.endsWith('.fixture.test')) return original.call(this, request, ...options);
        const require = (condition, message) => { if (!condition) throw new Error(message); };
        const complete = `/v1/open/files/${file}:complete`;
        const reply = (data) => {
            const response = new Response(JSON.stringify({code: 0, data}), {status: 200});
            Object.defineProperty(response, 'url', {value: request.url});
            return response;
        };
        if (step === 1) {
            require(url.href === 'https://objects.fixture.test/part?signature=first', 'unexpected PUT');
            require(request.method === 'PUT' && request.credentials === 'omit', 'storage credentials');
            require(request.redirect === 'error' && !request.headers.has('authorization'), 'storage authorization');
            require(await request.text() === 'abc', 'unexpected bytes');
            step++;
            throw new Error('lost receipt after accepting the bytes');
        }
        require(url.hostname === 'upload-checkpoint.fixture.test', 'unexpected origin');
        require(request.headers.get('authorization') === 'Bearer wasm-fixture', 'platform authorization');
        require(request.method === 'POST' && request.headers.has('x-request-id'), 'missing platform request identity');
        const body = await request.json();
        if (step === 0) {
            require(url.pathname === '/v1/open/files:presign', 'unexpected first plan route');
            require(body.size === 3 && !body.upload_session_ref && body.sha256.length === 64, 'file source');
            step++;
            return reply({upload_session_ref: session, complete_url: complete,
                parts: [{n: 1, url: 'https://objects.fixture.test/part?signature=first'}]});
        }
        if (step === 2) {
            require(url.pathname === '/v1/open/files:presign' && body.upload_session_ref === session, 'wrong renewed session');
            step++;
            return reply({upload_session_ref: session, complete_url: complete,
                parts: [], uploaded_parts: [{n: 1, etag: 'verified'}]});
        }
        require(step === 3 && url.pathname === complete && JSON.stringify(body.etags) === '["verified"]', 'wrong completion');
        step++;
        return reply({file_ref: file});
    };
    return () => { globalThis.fetch = original; return step; };
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = installOpenFileFixture)]
    fn install_open_file_fixture(file: &str, session: &str) -> Function;
}

/// Runs one upload attempt after reopening IndexedDB, without reusing a client or live state.
async fn attempt(backend: &StorageBackend) -> SdkResult<String> {
    let store = StorageFactory::create_sdk_storage(backend).await?;
    let mut checkpoint: OpenFileUploadCheckpoint = store
        .load_session_data(CHECKPOINT)
        .await?
        .map(|data| serde_json::from_slice(&data).unwrap())
        .unwrap_or_default();
    OpenFileClient::new(ISSUER)?
        .upload_checkpointed(
            "wasm-fixture",
            "queued.txt",
            "text/plain",
            Bytes::from_static(b"abc"),
            &mut checkpoint,
            async |state| {
                store
                    .store_session_data(CHECKPOINT, &serde_json::to_vec(state).unwrap())
                    .await
            },
        )
        .await
}

/// Continues from IndexedDB and accepts the original part's storage-verified ETag.
#[wasm_bindgen_test]
async fn reopens_indexeddb_and_recovers_the_storage_receipt() {
    let restore = install_open_file_fixture(FILE, &uuid::Uuid::now_v7().to_string());
    let backend = StorageBackend::IndexedDb {
        database_name: format!("open-file-checkpoint-{}", uuid::Uuid::new_v4()),
    };
    let first = attempt(&backend).await;
    let recovered = attempt(&backend).await;
    let steps = restore.call0(&JsValue::UNDEFINED).unwrap();
    assert!(first.is_err());
    assert_eq!(recovered.unwrap(), FILE);
    assert_eq!(steps.as_f64(), Some(4.0));
}

#[cfg(feature = "updates")]
mod bound_queue {
    use super::*;
    use std::{sync::Arc, time::Duration};

    use mp_kernel::{
        host_key::GeneratedHostKey,
        ids::{OpaqueToken, PublicIdKind, TokenPrefix},
    };
    use mp_sdk_core::{
        app_session::{AppSession, BindOptions},
        device_session::DeviceSigner,
        file_transfer::FileTransferStatus,
        open_files::OpenFileQueue,
        MpConfig, MpSdk, MpSdkBuilder,
    };
    use serde_json::json;

    const PLATFORM: &str = "https://bound-upload.fixture.test";

    #[wasm_bindgen(inline_js = r#"
export function mockBoundQueue(input) {
    const f = JSON.parse(input);
    const original = globalThis.fetch;
    let phase = 0;
    let starts = 0;
    let renewals = 0;
    let writes = 0;
    const complete = `/v1/open/files/${f.file}:complete`;
    globalThis.fetch = async function (request, ...options) {
        const url = new URL(request.url);
        if (!url.hostname.endsWith('.fixture.test')) return original.call(this, request, ...options);
        const require = (condition, message) => { if (!condition) throw new Error(message); };
        const reply = (value) => {
            const response = new Response(JSON.stringify(value), {status: 200, headers: {'content-type': 'application/json'}});
            Object.defineProperty(response, 'url', {value: request.url});
            return response;
        };
        const data = (value) => reply({code: 0, data: value});
        switch (url.pathname) {
            case '/v1/dist/device:register': return data(f.enrollment);
            case '/v1/dist/launch:check': return data({allowed: true, app_id: f.app, path: 'pages/index',
                launch_ticket: f.tickets.shift(), ticket_expires_at: f.expires, capabilities: ['file'], scopes: ['file.write'],
                allowed_domains: {request: [], download: [], upload: [], socket: []}});
            case '/oauth2/device:challenge': return data({challenge: 'A'.repeat(43), expires_in: 60});
            case '/oauth2/device:session': return data(f.device_session);
            case '/oauth2/authorize': {
                require((await request.json()).scope === 'file.write', 'incorrect application grant');
                return data({status: 'code', code: f.code, expires_in: 60});
            }
            case '/oauth2/token': return reply({access_token: f.access, token_type: 'Bearer', scope: 'file.write', expires_in: 900});
            case '/v1/open/files:presign': {
                require(request.headers.get('authorization') === `Bearer ${f.access}`, 'incorrect presign bearer');
                const source = await request.json();
                require(source.content_type === 'text/plain' && source.size === 3, 'restored metadata changed');
                if (!source.upload_session_ref) {
                    require(starts++ === 0, 'allocated a second session');
                    return data({upload_session_ref: f.session, complete_url: complete,
                        parts: [{n: 1, url: 'https://bound-object.fixture.test/initial'}]});
                }
                require(source.upload_session_ref === f.session && renewals++ === 0, 'wrong renewed session');
                return data({upload_session_ref: f.session, complete_url: complete, uploaded_parts: [],
                    parts: [{n: 1, url: 'https://bound-object.fixture.test/renewed'}]});
            }
            case '/initial':
            case '/renewed': {
                require(request.method === 'PUT' && request.credentials === 'omit' && !request.headers.has('authorization'), 'object credentials');
                require(await request.text() === 'abc', 'restored bytes differ');
                writes++;
                if (url.pathname === '/initial') throw new Error('first browser attempt was interrupted');
                return new Response(null, {status: 200, headers: {'etag': 'received'}});
            }
            case complete:
                require(phase++ === 0 && JSON.stringify((await request.json()).etags) === '["received"]', 'wrong completion');
                return data({file_ref: f.file});
            default: throw new Error(`unexpected fixture path: ${url.pathname}`);
        }
    };
    return () => { globalThis.fetch = original; return [starts, renewals, writes, phase].join(':'); };
}
"#)]
    extern "C" {
        #[wasm_bindgen(js_name = mockBoundQueue)]
        fn mock_bound_queue(input: &str) -> Function;
    }

    struct Signer;

    #[async_trait::async_trait(?Send)]
    impl DeviceSigner for Signer {
        /// Uses one device key before and after SDK reopening.
        fn public_key(&self) -> [u8; 32] {
            [13; 32]
        }

        /// Supplies the signature consumed by this local Auth fixture.
        async fn sign(&self, _message: &[u8]) -> SdkResult<[u8; 64]> {
            Ok([17; 64])
        }
    }

    /// Creates and binds a new foundation with the same browser storage scope.
    async fn bind(
        host: &GeneratedHostKey,
        root: &str,
        app: &str,
        token: &str,
    ) -> (Arc<MpSdk>, AppSession) {
        let sdk = MpSdkBuilder::new(MpConfig {
            host_key: host.host_key.clone(),
            host_secret: host.secret.clone(),
            base_url: PLATFORM.into(),
            storage_root: root.into(),
        })
        .device("file-queue-browser", "web", Arc::new(Signer))
        .build()
        .await
        .unwrap();
        let plan = sdk.prepare_launch(app).await.unwrap();
        let app = sdk
            .bind_app(
                app,
                BindOptions {
                    launch_ticket: plan.ticket.as_deref().unwrap(),
                    host_user_token: Some(token),
                },
            )
            .await
            .unwrap();
        (sdk, app)
    }

    /// Waits for a queued attempt to settle with the expected status.
    async fn wait(queue: &OpenFileQueue, task: &str, status: FileTransferStatus) {
        mp_sdk_core::time::timeout(Duration::from_secs(8), async {
            loop {
                let snapshot = queue.get_task(task).await.unwrap();
                if snapshot.status == status {
                    return;
                }
                assert!(
                    !matches!(
                        snapshot.status,
                        FileTransferStatus::Completed | FileTransferStatus::Failed
                    ),
                    "{:?}",
                    snapshot
                );
                mp_sdk_core::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .unwrap();
    }

    /// Reopens the application queue and uses its persisted bytes without a host-provided payload.
    #[wasm_bindgen_test]
    async fn open_queue_recovers_the_original_source_from_indexeddb() {
        let host = GeneratedHostKey::generate().unwrap();
        let root = format!("bound-file-queue-{}", uuid::Uuid::new_v4());
        let app = PublicIdKind::MiniApp.encode(88);
        let host_user = OpaqueToken::generate(TokenPrefix::HostUser).unwrap();
        let token = |prefix| OpaqueToken::generate(prefix).unwrap().expose().to_owned();
        let future = (chrono::Utc::now() + chrono::Duration::days(14)).to_rfc3339();
        let fixture = json!({"app": app, "file": FILE, "session": uuid::Uuid::now_v7().to_string(),
            "expires": (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
            "tickets": [token(TokenPrefix::LaunchTicket), token(TokenPrefix::LaunchTicket), token(TokenPrefix::LaunchTicket)],
            "enrollment": {"device_key_ref": PublicIdKind::DeviceKey.encode(99), "manifest_token": token(TokenPrefix::Manifest), "manifest_token_expires_at": future},
            "device_session": {"device_session": token(TokenPrefix::DeviceSession), "expires_in": 86400, "user_ref": PublicIdKind::EndUser.encode(34)},
            "access": token(TokenPrefix::AccessToken), "code": token(TokenPrefix::AuthorizationCode)});
        let restore = mock_bound_queue(&fixture.to_string());
        let (sdk, bound) = bind(&host, &root, &app, host_user.expose()).await;
        let queue = bound.open_file_queue().await.unwrap();
        let task = queue
            .enqueue_upload("web.txt", "text/plain", Bytes::from_static(b"abc"))
            .await
            .unwrap();
        wait(&queue, &task.task_id, FileTransferStatus::Failed).await;
        sdk.shutdown().await.unwrap();
        drop(queue);

        let (sdk, bound) = bind(&host, &root, &app, host_user.expose()).await;
        let reopened = bound.open_file_queue().await.unwrap();
        assert_eq!(
            reopened.get_task(&task.task_id).await.unwrap().status,
            FileTransferStatus::Failed
        );
        reopened.retry_task(&task.task_id).await.unwrap();
        wait(&reopened, &task.task_id, FileTransferStatus::Completed).await;
        assert_eq!(
            reopened
                .get_task(&task.task_id)
                .await
                .unwrap()
                .file_id
                .as_deref(),
            Some(FILE)
        );
        sdk.unbind_app(&app, false).await.unwrap();
        assert!(reopened.list_tasks().await.is_err());
        let launch = sdk.prepare_launch(&app).await.unwrap();
        let rebound = sdk
            .bind_app(
                &app,
                BindOptions {
                    launch_ticket: launch.ticket.as_deref().unwrap(),
                    host_user_token: Some(host_user.expose()),
                },
            )
            .await
            .unwrap();
        assert!(rebound
            .open_file_queue()
            .await
            .unwrap()
            .list_tasks()
            .await
            .unwrap()
            .is_empty());
        sdk.shutdown().await.unwrap();
        assert_eq!(
            restore
                .call0(&JsValue::UNDEFINED)
                .unwrap()
                .as_string()
                .as_deref(),
            Some("1:1:2:1")
        );
    }
}
