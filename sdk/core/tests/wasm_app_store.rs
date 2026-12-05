//! Tests bound application storage against browser IndexedDB.

#![cfg(all(target_arch = "wasm32", feature = "store", feature = "updates"))]

use std::sync::Arc;

use js_sys::Function;
use mp_kernel::{
    host_key::GeneratedHostKey,
    ids::{OpaqueToken, PublicIdKind, TokenPrefix},
};
use mp_sdk_core::{
    app_session::{AppSession, BindOptions},
    device_session::DeviceSigner,
    MpConfig, MpSdk, MpSdkBuilder, SdkResult,
};
use serde_json::json;
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

#[wasm_bindgen(inline_js = r#"
export function installAppStoreFixture(fixtureJson) {
    const fixture = JSON.parse(fixtureJson);
    const original = globalThis.fetch;
    const cloud = new Map();
    let version = 0;
    globalThis.fetch = async function (request, ...options) {
        const url = new URL(request.url);
        if (!fixture.origins.includes(url.origin)) {
            return original.call(this, request, ...options);
        }
        const reply = (data) => {
            const response = new Response(JSON.stringify({ code: 0, data }), {
                status: 200, headers: { 'content-type': 'application/json' },
            });
            Object.defineProperty(response, 'url', { value: request.url });
            return response;
        };
        if (fixture.access_token) {
            switch (url.pathname) {
                case '/oauth2/authorize':
                    if ((await request.json()).scope !== 'store.sync') throw new Error('incorrect Store scope');
                    return reply({status:'code', code:fixture.code, expires_in:60});
                case '/oauth2/token':
                    return new Response(JSON.stringify({token_type:'Bearer', access_token:fixture.access_token, scope:'store.sync', expires_in:900}), {status:200});
                case '/v1/open/store:push': {
                    if (!request.headers.has('x-request-id')) throw new Error('missing request ID');
                    if (request.headers.get('authorization') !== `Bearer ${fixture.access_token}`) throw new Error('incorrect Store bearer');
                    const {items} = await request.json();
                    const applied = items.map(({key, value, base_version}) => {
                        if ((cloud.get(key)?.version ?? 0) !== base_version) throw new Error('incorrect Store base version');
                        cloud.set(key, {key, value, version:++version, deleted:value === null});
                        return {key, version};
                    });
                    return reply({applied, conflicts:[]});
                }
                case '/v1/open/store': {
                    const since = Number(url.searchParams.get('since'));
                    const items = Array.from(cloud.values()).filter(item => item.version > since).sort((a,b) => a.version - b.version);
                    return reply({items, next_since: items.at(-1)?.version ?? since, has_more:false});
                }
            }
        }
        if (!request.headers.has('x-host-sign') || request.method !== 'POST') {
            throw new Error('expected a signed platform POST');
        }
        const body = await request.json();
        switch (url.pathname) {
            case '/v1/dist/device:register': return reply(fixture.enrollment);
            case '/oauth2/device:challenge':
                return reply({ challenge: 'A'.repeat(43), expires_in: 60 });
            case '/oauth2/device:session': return reply(fixture.device_session);
            case '/v1/dist/launch:check': {
                const ticket = fixture.tickets.shift();
                if (!ticket) throw new Error('unexpected launch check');
                return reply({
                    allowed: true, app_id: body.app_id, path: 'pages/index',
                    launch_ticket: ticket, ticket_expires_at: fixture.ticket_expires_at,
                    capabilities: ['store', 'p2p'], scopes: fixture.access_token ? ['store.sync'] : [],
                    allowed_domains: {request: [], download: [], upload: [], socket: []},
                });
            }
            default: throw new Error(`unexpected fixture route: ${url.pathname}`);
        }
    };
    return () => { globalThis.fetch = original; };
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = installAppStoreFixture)]
    fn install_app_store_fixture(fixture_json: &str) -> Function;
}

struct RestoreFetch(Function);

impl Drop for RestoreFetch {
    /// Restores fetch for unrelated tests.
    fn drop(&mut self) {
        let _ = self.0.call0(&JsValue::UNDEFINED);
    }
}

struct BrowserSigner;

#[async_trait::async_trait(?Send)]
impl DeviceSigner for BrowserSigner {
    /// Supplies the enrolled browser fixture key.
    fn public_key(&self) -> [u8; 32] {
        [2; 32]
    }

    /// Returns the fixture signature accepted by the local Auth double.
    async fn sign(&self, _input: &[u8]) -> SdkResult<[u8; 64]> {
        Ok([3; 64])
    }
}

/// Creates a separate browser SDK with an isolated database name.
async fn host(origin: &str) -> Arc<MpSdk> {
    let host = GeneratedHostKey::generate().unwrap();
    MpSdkBuilder::new(MpConfig {
        host_key: host.host_key,
        host_secret: host.secret,
        base_url: origin.into(),
        storage_root: format!("app-store-fixture-{}", uuid::Uuid::new_v4()).into(),
    })
    .device("browser-store-contract", "web", Arc::new(BrowserSigner))
    .store_limit_bytes(1024)
    .build()
    .await
    .unwrap()
}

/// Obtains a launch ticket and device binding for the selected application.
async fn bind(sdk: &Arc<MpSdk>, app_id: &str) -> AppSession {
    let ticket = sdk.prepare_launch(app_id).await.unwrap().ticket.unwrap();
    #[cfg(feature = "p2p")]
    {
        let request = json!({"__mp": {
            "v": 1, "appId": app_id, "ticket": ticket, "rid": uuid::Uuid::now_v7()
        }});
        let rejected = sdk
            .bridge_invoke(
                "MPP2P",
                "MPP2P.discover",
                &request.to_string(),
                Some(app_id),
            )
            .unwrap_err();
        assert_eq!(rejected.error_code(), 9012);
        assert_eq!(
            rejected.to_failure_body("MPP2P.discover")["details"]["reason"],
            "not_compiled"
        );
    }
    let session = sdk
        .bind_app(
            app_id,
            BindOptions {
                launch_ticket: &ticket,
                host_user_token: None,
            },
        )
        .await
        .unwrap();
    #[cfg(feature = "p2p")]
    assert_eq!(session.p2p().err().unwrap().error_code(), 9012);
    session
}

/// Validates same-key isolation, persisted reopen and selective clearing in Chromium.
#[wasm_bindgen_test]
async fn should_persist_and_clear_only_the_bound_browser_store() {
    let origins = ["https://store-a.invalid", "https://store-b.invalid"];
    let manifest = OpaqueToken::generate(TokenPrefix::Manifest).unwrap();
    let session = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let tickets: Vec<_> = (0..5)
        .map(|_| OpaqueToken::generate(TokenPrefix::LaunchTicket).unwrap())
        .collect();
    let fixture = json!({
        "origins": origins,
        "enrollment": {
            "device_key_ref": PublicIdKind::DeviceKey.encode(81),
            "manifest_token": manifest.expose(),
            "manifest_token_expires_at": (mp_sdk_core::time::utc_now() + chrono::Duration::days(30)).to_rfc3339(),
        },
        "device_session": {
            "device_session": session.expose(), "expires_in": 86400,
            "user_ref": PublicIdKind::EndUser.encode(82),
        },
        "tickets": tickets.iter().map(OpaqueToken::expose).collect::<Vec<_>>(),
        "ticket_expires_at": (mp_sdk_core::time::utc_now() + chrono::Duration::hours(24)).to_rfc3339(),
    });
    let _fetch = RestoreFetch(install_app_store_fixture(&fixture.to_string()));
    let first = host(origins[0]).await;
    let second = host(origins[1]).await;
    let app = PublicIdKind::MiniApp.encode(83);
    let other_app = PublicIdKind::MiniApp.encode(84);
    let a = bind(&first, &app).await.store().unwrap();
    let b = bind(&first, &other_app).await.store().unwrap();
    let c = bind(&second, &app).await.store().unwrap();
    a.set("key", vec![1], None).await.unwrap();
    b.set("key", vec![2], None).await.unwrap();
    c.set("key", vec![3], None).await.unwrap();

    assert_eq!(
        a.set("key", vec![4; 1022], None)
            .await
            .unwrap_err()
            .error_code(),
        1304
    );
    assert_eq!(a.get("key").await.unwrap(), Some(vec![1]));
    let usage = a.info().await.unwrap();
    assert_eq!((usage.keys, usage.bytes, usage.limit_bytes), (1, 4, 1024));
    a.set("key", vec![1; 1021], None).await.unwrap();
    assert_eq!(a.info().await.unwrap().bytes, 1024);
    assert_eq!(b.info().await.unwrap().bytes, 4);
    a.set("key", vec![1], None).await.unwrap();

    let prefix = "draft%_\u{ffff}";
    let before = format!("{prefix}\u{10ffff}");
    let after = format!("{before}draft");
    a.set(&before, vec![4], None).await.unwrap();
    a.set(&after, vec![5], None).await.unwrap();
    a.set(&format!("{prefix}expired"), vec![6], Some(0))
        .await
        .unwrap();
    a.set("draftAB", vec![7], None).await.unwrap();
    let first_page = a.query(prefix, 1, None).await.unwrap();
    assert_eq!(first_page.items.len(), 1);
    assert_eq!(first_page.items[0].key, before);
    assert_eq!(first_page.items[0].value, vec![4]);
    let last_page = a
        .query(prefix, 1, first_page.next_cursor.as_deref())
        .await
        .unwrap();
    assert_eq!(last_page.items.len(), 1);
    assert_eq!(last_page.items[0].key, after);
    assert!(last_page.next_cursor.is_none());
    assert_eq!(a.clear().await.unwrap(), 5);
    assert!(a.query("", 0, None).await.unwrap().items.is_empty());
    assert_eq!(b.get("key").await.unwrap(), Some(vec![2]));
    assert_eq!(c.get("key").await.unwrap(), Some(vec![3]));
    for index in 0..66 {
        a.set(&format!("x{index:02}"), Vec::new(), None)
            .await
            .unwrap();
    }
    let usage = a.info().await.unwrap();
    assert_eq!((usage.keys, usage.bytes), (66, 198));
    assert_eq!(
        a.set("x66", vec![0; 824], None)
            .await
            .unwrap_err()
            .error_code(),
        1304
    );
    assert_eq!(a.clear().await.unwrap(), 66);
    a.set("key", vec![1], None).await.unwrap();

    first.unbind_app(&app, true).await.unwrap();
    assert_eq!(a.get("key").await.unwrap_err().error_code(), 9010);
    let reopened = bind(&first, &app).await.store().unwrap();
    assert_eq!(reopened.get("key").await.unwrap(), Some(vec![1]));
    first.unbind_app(&app, false).await.unwrap();
    let cleared = bind(&first, &app).await.store().unwrap();
    assert_eq!(cleared.get("key").await.unwrap(), None);
    assert_eq!(b.get("key").await.unwrap(), Some(vec![2]));
    assert_eq!(c.get("key").await.unwrap(), Some(vec![3]));

    first.unbind_app(&app, false).await.unwrap();
    first.unbind_app(&other_app, false).await.unwrap();
    second.unbind_app(&app, false).await.unwrap();
    first.shutdown().await.unwrap();
    second.shutdown().await.unwrap();
}

/// Saves an IndexedDB checkpoint, then uses it to publish a delete after rebinding.
#[wasm_bindgen_test]
async fn should_sync_indexeddb_batches_across_a_binding_reopen() {
    let origin = "https://cloud-store.invalid";
    let manifest = OpaqueToken::generate(TokenPrefix::Manifest).unwrap();
    let session = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).unwrap();
    let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
    let tickets: Vec<_> = (0..2)
        .map(|_| OpaqueToken::generate(TokenPrefix::LaunchTicket).unwrap())
        .collect();
    let now = mp_sdk_core::time::utc_now();
    let fixture = json!({
        "origins": [origin], "code": code.expose(), "access_token": access.expose(),
        "enrollment": {"device_key_ref": PublicIdKind::DeviceKey.encode(81), "manifest_token": manifest.expose(),
            "manifest_token_expires_at": (now + chrono::Duration::days(30)).to_rfc3339()},
        "device_session": {"device_session":session.expose(), "expires_in":86_400, "user_ref":PublicIdKind::EndUser.encode(82)},
        "tickets":tickets.iter().map(OpaqueToken::expose).collect::<Vec<_>>(),
        "ticket_expires_at":(now + chrono::Duration::hours(24)).to_rfc3339(),
    });
    let _fetch = RestoreFetch(install_app_store_fixture(&fixture.to_string()));
    let sdk = host(origin).await;
    let app = PublicIdKind::MiniApp.encode(83);
    let store = bind(&sdk, &app).await.store().unwrap();
    store.set("draft", vec![9, 0, 199], None).await.unwrap();
    assert_eq!(store.sync().await.unwrap().pushed, 1);
    sdk.unbind_app(&app, true).await.unwrap();
    let reopened = bind(&sdk, &app).await.store().unwrap();
    assert_eq!(reopened.get("draft").await.unwrap(), Some(vec![9, 0, 199]));
    reopened.delete("draft").await.unwrap();
    assert_eq!(reopened.sync().await.unwrap().pushed, 1);
    assert!(reopened.get("draft").await.unwrap().is_none());
    sdk.unbind_app(&app, false).await.unwrap();
    sdk.shutdown().await.unwrap();
}
