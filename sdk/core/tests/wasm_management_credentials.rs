//! Browser contracts for the generated developer console client.
#![cfg(all(target_arch = "wasm32", feature = "management-dev"))]

use js_sys::{Array, Function};
use mp_sdk_core::management::{generated::dev, ManagementPipeline, PipelineConfig};
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

#[wasm_bindgen(inline_js = r#"
export function installRefreshFixture(concurrency, mode) {
    const original = globalThis.fetch;
    let rejected = 0;
    let refreshed = 0;
    let replayed = 0;
    let release;
    const allInitialRequests = new Promise(resolve => { release = resolve; });
    let sawRefresh;
    let releaseRefresh;
    const refreshStarted = new Promise(resolve => { sawRefresh = resolve; });
    const allowRefresh = new Promise(resolve => { releaseRefresh = resolve; });
    const sentIds = new Set();
    const replayedIds = new Set();
    globalThis.fetch = async function(request, ...opts) {
        const url = new URL(request.url);
        if (url.origin !== "https://console.invalid") return original.call(this, request, ...opts);
        const envelope = (status, code, data) => {
            const response = new Response(JSON.stringify({ code, data }), {
                status, headers: { "content-type": "application/json" }
            });
            Object.defineProperty(response, "url", { value: request.url });
            return response;
        };
        if (url.pathname === "/api/v1/dev/auth/refresh") {
            refreshed++;
            if (mode === "denied") return envelope(401, 1101, null);
            if (request.method !== "POST"
                || request.credentials !== "omit" || request.redirect !== "error"
                || request.headers.has("authorization")
                || (await request.json()).refresh_token !== "old-refresh") {
                return envelope(400, 1001, null);
            }
            if (mode === "replace") {
                sawRefresh();
                await allowRefresh;
            }
            return envelope(200, 0, { access_token: "new-access", refresh_token: "new-refresh" });
        }
        const mutation = url.pathname === "/api/v1/dev/inbox:mark-read";
        if (!mutation && url.pathname !== "/api/v1/dev/user/info") return envelope(404, 1002, null);
        const bearer = request.headers.get("authorization");
        const requestId = request.headers.get("x-request-id");
        if (bearer === "Bearer old-access") {
            if (mutation) sentIds.add(requestId);
            if (++rejected === concurrency) release();
            await allInitialRequests;
            return envelope(401, 1101, null);
        }
        if (mode === "replace" && bearer === "Bearer replacement-access") {
            return envelope(200, 0, {
                buttons: [], home_path: "/", locale: "zh-CN", orgs: [],
                roles: [], user_ref: "new-developer-ref", username: "replacement"
            });
        }
        if (bearer !== "Bearer new-access") return envelope(401, 1102, null);
        if (mutation) {
            if (!requestId || !sentIds.has(requestId) || replayedIds.has(requestId)) {
                return envelope(400, 1001, null);
            }
            replayedIds.add(requestId);
            replayed++;
            return envelope(200, 0, await request.json());
        }
        replayed++;
        return envelope(200, 0, {
            buttons: [], home_path: "/", locale: "zh-CN", orgs: [],
            roles: [], user_ref: "developer-ref", username: "developer"
        });
    };
    const done = () => {
        globalThis.fetch = original;
        return [rejected, refreshed, replayed, sentIds.size, replayedIds.size];
    };
    return [done, refreshStarted, releaseRefresh];
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = installRefreshFixture)]
    fn install_refresh_fixture(concurrency: u32, mode: &str) -> Array;
}

/// Installs the initial credential pair for a test console instance.
fn pipeline() -> ManagementPipeline {
    let pipeline = ManagementPipeline::new(PipelineConfig {
        base_url: "https://console.invalid".into(),
        accept_language: None,
    });
    pipeline
        .set_credentials(
            mp_contract::Surface::Dev,
            "old-access".into(),
            "old-refresh".into(),
        )
        .unwrap();
    pipeline
}

/// Restores the browser's Fetch and reads the fixture's observations.
fn conclude(fixture: &Array) -> Vec<u32> {
    let done: Function = fixture.get(0).into();
    let counts: Array = done.call0(&JsValue::UNDEFINED).unwrap().into();
    counts
        .iter()
        .map(|value| value.as_f64().unwrap() as u32)
        .collect()
}

/// Coalesces twenty expired writes and replays each body under its original request ID.
#[wasm_bindgen_test]
async fn should_refresh_once_when_concurrent_401() {
    let fixture = install_refresh_fixture(20, "ok");
    let pipeline = pipeline();
    let result = futures::future::join_all(
        (0..20).map(|n| dev::inbox::mark_read(&pipeline, serde_json::json!({"id": n}))),
    )
    .await;
    assert_eq!(conclude(&fixture), [20, 1, 20, 20, 20]);
    for (n, response) in result.into_iter().enumerate() {
        assert_eq!(response.unwrap()["id"], n);
    }
}

/// A 1101 at the refresh endpoint clears the rejected session without recursion.
#[wasm_bindgen_test]
async fn should_share_denied_refresh_without_recursive_requests() {
    use mp_sdk_core::management::ManagementError;
    let fixture = install_refresh_fixture(2, "denied");
    let pipeline = pipeline();
    let result = futures::future::join_all(
        (0..2).map(|_| dev::auth::user_info(&pipeline, mp_contract::Empty {})),
    )
    .await;
    let after = dev::auth::user_info(&pipeline, mp_contract::Empty {}).await;
    assert_eq!(conclude(&fixture), [2, 1, 0, 0, 0]);
    assert!(result
        .into_iter()
        .all(|response| { matches!(response, Err(ManagementError::Api { code: 1101, .. })) }));
    assert!(matches!(
        after,
        Err(ManagementError::Api { code: 1102, .. })
    ));
}

/// Changing the active account fences the old response and prevents its request replay.
#[wasm_bindgen_test]
async fn should_ignore_late_refresh_after_console_session_replacement() {
    use mp_sdk_core::management::ManagementError;
    let fixture = install_refresh_fixture(1, "replace");
    let pipeline = pipeline();
    let replace = async {
        let started: js_sys::Promise = fixture.get(1).into();
        wasm_bindgen_futures::JsFuture::from(started).await.unwrap();
        let result = pipeline.set_credentials(
            mp_contract::Surface::Dev,
            "replacement-access".into(),
            "replacement-refresh".into(),
        );
        let release: Function = fixture.get(2).into();
        release.call0(&JsValue::UNDEFINED).unwrap();
        result
    };
    let (stale, replaced) = futures::join!(
        dev::auth::user_info(&pipeline, mp_contract::Empty {}),
        replace,
    );
    let active = dev::auth::user_info(&pipeline, mp_contract::Empty {}).await;
    assert_eq!(conclude(&fixture), [1, 1, 0, 0, 0]);
    replaced.unwrap();
    assert!(matches!(
        stale,
        Err(ManagementError::Api { code: 1101, .. })
    ));
    assert_eq!(active.unwrap().username, "replacement");
}
