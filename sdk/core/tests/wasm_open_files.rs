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
