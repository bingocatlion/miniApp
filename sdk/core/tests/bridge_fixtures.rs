//! Desktop E-FX validation against the shared versioned bridge catalog.

#![cfg(all(not(target_arch = "wasm32"), feature = "updates"))]

#[allow(dead_code)] // This target uses the launch subset of the shared signed host.
#[path = "support/signed_host.rs"]
mod signed_host;

use std::{collections::HashMap, sync::Arc, time::Duration};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
#[cfg(feature = "im")]
use ed25519_dalek::Signature;
use mp_kernel::ids::{OpaqueToken, PublicIdKind, TokenPrefix};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
#[cfg(feature = "request")]
use tokio::{io::AsyncReadExt, net::TcpListener};

use signed_host::{exchange, read_request, reply, AppBindingFixture};

/// Adapts the shared failure fixture to the qualified event under test.
fn fixture_failure(catalog: &Value, name: &str, event: &str) -> Value {
    let mut body = catalog["failures"]
        .as_array()
        .unwrap()
        .iter()
        .find(|failure| failure["name"] == name)
        .unwrap()["result"]
        .clone();
    let message = body["errMsg"].as_str().unwrap();
    let (_, phrase) = message.split_once(":fail ").unwrap();
    body["errMsg"] = json!(format!("{event}:fail {phrase}"));
    body
}

/// Rejects a scope outside the bound ticket before opening a developer grant or any UI.
#[tokio::test]
async fn should_return_the_bridge_invalid_scope_for_a_bound_developer_authorization() {
    use mp_sdk_core::app_session::BindOptions;

    let fixture = AppBindingFixture::new().await;
    let ticket = fixture.authorize(true).await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let ((), bound) =
        tokio::join!(
        fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
            "device_session":device.expose(), "expires_in":86400, "user_ref":fixture.user_ref
        }})),
        fixture.sdk.bind_app(&fixture.app_id, BindOptions {
            launch_ticket: &ticket, host_user_token: Some(fixture.host_user.expose())
        }),
    );
    bound.unwrap();
    let request = json!({"scopes":["outside.launch"], "__mp":{
        "v":1,"appId":fixture.app_id,"ticket":ticket,"rid":"0193fc00-0000-7000-8000-000000000001"
    }});
    let error = fixture
        .sdk
        .bridge_invoke_async(
            "MPAuth",
            "MPAuth.authorize",
            &request.to_string(),
            Some(&fixture.app_id),
        )
        .await
        .unwrap_err();
    let catalog: Value =
        serde_json::from_str(include_str!("../../tests/bridge-fixtures/catalog.json")).unwrap();
    assert_eq!(
        error.to_failure_body("MPAuth.authorize"),
        fixture_failure(&catalog, "invalid_scope", "MPAuth.authorize")
    );
}

/// Sends a device-bound partial approval or denial through the trusted consent port.
#[tokio::test]
async fn should_submit_developer_consent_and_return_only_the_granted_scope_and_pkce() {
    use mp_sdk_core::{
        app_session::BindOptions,
        developer_auth::{ConsentDecision, ConsentPrompt, ConsentUi},
        SdkResult,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct Consent(AtomicUsize);
    #[async_trait::async_trait]
    impl ConsentUi for Consent {
        async fn decide(&self, prompt: ConsentPrompt) -> SdkResult<ConsentDecision> {
            assert_eq!(prompt.app.name, "Fixture app");
            assert_eq!(prompt.scopes[0].scope, "profile");
            assert_eq!(prompt.scopes[0].description, "Read public profile");
            Ok(if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                ConsentDecision::Approve {
                    granted_scopes: vec!["profile".into()],
                }
            } else {
                ConsentDecision::Deny
            })
        }
    }
    let consent = Arc::new(Consent::default());
    let fixture =
        AppBindingFixture::with_builder(|builder| builder.consent_ui(consent.clone())).await;
    let ticket = fixture
        .authorize_for_scopes(
            &fixture.app_id,
            true,
            &[],
            None,
            None,
            &["openid", "profile"],
        )
        .await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let ((), bound) = tokio::join!(
        fixture.reply_to_binding(
            "200 OK",
            json!({"code":0,"data":{
        "device_session":device.expose(), "expires_in":86400,"user_ref":fixture.user_ref}})
        ),
        fixture.sdk.bind_app(
            &fixture.app_id,
            BindOptions {
                launch_ticket: &ticket,
                host_user_token: Some(fixture.host_user.expose())
            }
        )
    );
    bound.unwrap();
    let request = json!({"scopes":["profile","openid"],"prompt":"consent","__mp":{
        "v":1,"appId":fixture.app_id,"ticket":ticket,"rid":"0193fc00-0000-7000-8000-000000000001"
    }})
    .to_string();
    let invoke = || {
        fixture.sdk.bridge_invoke_async(
            "MPAuth",
            "MPAuth.authorize",
            &request,
            Some(&fixture.app_id),
        )
    };
    let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).unwrap();
    let simulate = |deny: bool| {
        let fixture = &fixture;
        let device = &device;
        let code = &code;
        async move {
            let (mut wire, headers, bytes) =
                read_request(&fixture.server, "/oauth2/authorize").await;
            assert_eq!(
                headers["authorization"],
                format!("Device {}", device.expose())
            );
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["client_id"], fixture.app_id);
            assert_eq!(body["scope"], "openid profile");
            assert_eq!(body["code_challenge_method"], "S256");
            let reference = URL_SAFE_NO_PAD.encode([u8::from(deny); 16]);
            reply(&mut wire, "200 OK",json!({"code":0,"data":{"status":"consent_required", "consent_ref":reference,
                "consent":{"app":{"name":"Fixture app"},"scopes":[{"scope":"profile","title":"Profile","description":"Read public profile"}]}}})).await;
            let (mut wire, headers, bytes) =
                read_request(&fixture.server, "/oauth2/authorize:consent").await;
            assert_eq!(
                headers["authorization"],
                format!("Device {}", device.expose())
            );
            let submitted: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(submitted["consent_ref"], reference);
            assert_eq!(submitted["decision"], if deny { "deny" } else { "approve" });
            assert_eq!(
                submitted["granted_scopes"],
                if deny { json!([]) } else { json!(["profile"]) }
            );
            let data = if deny {
                json!({"status":"denied"})
            } else {
                json!({"status":"code","code":code.expose(),"expires_in":60,"granted_scopes":["profile"]})
            };
            reply(&mut wire, "200 OK", json!({"code":0,"data":data})).await;
            body["code_challenge"].as_str().unwrap().to_owned()
        }
    };
    let (approved, proof) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(invoke(), simulate(false))
    })
    .await
    .unwrap();
    let approved = approved.unwrap();
    assert_eq!(approved["code"], code.expose());
    assert_eq!(approved["granted_scopes"], json!(["profile"]));
    assert_eq!(approved["expires_in"], 60);
    assert_eq!(
        URL_SAFE_NO_PAD.encode(Sha256::digest(approved["code_verifier"].as_str().unwrap())),
        proof
    );
    let (denied, next) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(invoke(), simulate(true))
    })
    .await
    .unwrap();
    assert_ne!(proof, next);
    let catalog: Value =
        serde_json::from_str(include_str!("../../tests/bridge-fixtures/catalog.json")).unwrap();
    assert_eq!(
        denied.unwrap_err().to_failure_body("MPAuth.authorize"),
        fixture_failure(&catalog, "user_cancelled", "MPAuth.authorize")
    );
}

/// Persists a launch event through the authorized bridge and delivers the signed platform batch.
#[tokio::test]
async fn should_track_and_flush_launch_events_for_the_ticket_release() {
    let fixture = AppBindingFixture::new().await;
    let ticket = fixture
        .authorize_for_release(true, &[], Some((7, "7.0.0")), Some(1211))
        .await;
    let envelope = json!({
        "v": 1, "appId": fixture.app_id, "ticket": ticket,
        "rid": "0193fc00-0000-7000-8000-000000000001",
    });
    let now = chrono::Utc::now().timestamp_millis();
    let track = json!({"__mp": envelope, "events": [{
        "type": "launch", "ts": now, "props": {"app_id": "foreign", "version_code": 999}
    }]});
    let app = Some(fixture.app_id.as_str());
    assert_eq!(
        fixture
            .sdk
            .bridge_invoke_async("MPUpdate", "MPUpdate.track", &track.to_string(), app)
            .await
            .unwrap(),
        json!({"queued": 1})
    );
    assert_eq!(
        fixture
            .sdk
            .event_queue(&fixture.app_id)
            .unwrap()
            .pending_count()
            .await
            .unwrap(),
        1
    );
    let flush = json!({"__mp": envelope}).to_string();
    let (result, batch) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            fixture
                .sdk
                .bridge_invoke_async("MPUpdate", "MPUpdate.flush", &flush, app),
            exchange(
                &fixture.server,
                "/v1/dist/events",
                &fixture.host,
                &fixture.signing_key,
                json!({"accepted": 1, "dropped": 0}),
            )
        )
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap(), json!({"sent": 1}));
    let event = &batch.body["events"][0];
    assert_eq!(event["app_id"], fixture.app_id);
    assert_eq!(event["version_code"], 7);
    assert_eq!(event["scene"], "1211");
    assert_eq!(event["type"], "launch");
    assert!(uuid::Uuid::parse_str(event["event_id"].as_str().unwrap()).is_ok());
    assert_eq!(
        chrono::DateTime::parse_from_rfc3339(event["ts"].as_str().unwrap())
            .unwrap()
            .timestamp_millis(),
        now
    );
    assert!(event.get("props").is_none());
    assert_eq!(
        fixture
            .sdk
            .bridge_invoke_async("MPUpdate", "MPUpdate.flush", &flush, app)
            .await
            .unwrap(),
        json!({"sent": 0})
    );
}

/// Rejects invalid batches before they make any durable queue changes.
#[tokio::test]
async fn should_reject_invalid_telemetry_batches_without_partially_queuing() {
    let fixture = AppBindingFixture::new().await;
    let ticket = fixture
        .authorize_for_release(true, &[], Some((7, "7.0.0")), None)
        .await;
    let envelope = json!({
        "v": 1, "appId": fixture.app_id, "ticket": ticket,
        "rid": "0193fc00-0000-7000-8000-000000000001",
    });
    let now = chrono::Utc::now().timestamp_millis();
    let valid = json!({"type": "launch", "ts": now});
    for events in [
        vec![valid.clone(), json!({"type":"private_note","ts":now})],
        vec![json!({"type":"launch","ts":i64::MAX})],
        vec![valid; 51],
    ] {
        let request = json!({"__mp": envelope, "events": events}).to_string();
        let error = fixture
            .sdk
            .bridge_invoke_async(
                "MPUpdate",
                "MPUpdate.track",
                &request,
                Some(&fixture.app_id),
            )
            .await
            .unwrap_err()
            .to_failure_body("MPUpdate.track");
        assert_eq!(error["code"], 1001);
        assert_eq!(error["details"]["fields"], json!(["events"]));
    }
    assert_eq!(
        fixture
            .sdk
            .event_queue(&fixture.app_id)
            .unwrap()
            .pending_count()
            .await
            .unwrap(),
        0
    );
}

/// Reads the build handshake and release receipt through the actual authorized bridge.
#[tokio::test]
async fn should_report_build_capabilities_and_the_selected_release_for_each_ticket() {
    let fixture = AppBindingFixture::new().await;
    let caps = ["file", "media", "store", "request"];
    let first = fixture
        .authorize_for_release(true, &caps, Some((1, "1.0.0")), None)
        .await;
    let second = fixture
        .authorize_for_release(false, &["store"], Some((2, "2.0.0")), Some(1211))
        .await;
    let legacy = fixture.authorize_with_capabilities(false, &caps).await;
    let catalog: Value =
        serde_json::from_str(include_str!("../../tests/bridge-fixtures/catalog.json")).unwrap();
    let request_id = &catalog["envelope"]["rid"];
    let success = |module: &str, event: &str| {
        catalog["modules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["module"] == module)
            .unwrap()["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["event"] == event)
            .unwrap()["success"]
            .clone()
    };
    let invoke = |module: &str, event: &str, ticket: &str| {
        let data =
            json!({"__mp": {"v":1, "appId":fixture.app_id, "ticket":ticket, "rid":request_id}});
        fixture
            .sdk
            .bridge_invoke(module, event, &data.to_string(), Some(&fixture.app_id))
    };
    let mut modules = vec!["MPAuth"];
    for (module, compiled) in [
        ("MPFile", cfg!(feature = "file")),
        ("MPMedia", cfg!(feature = "media")),
        ("MPStore", cfg!(feature = "store")),
        ("MPRequest", cfg!(feature = "request")),
        ("MPUpdate", true),
        ("MPIM", cfg!(feature = "im")),
        ("MPP2P", cfg!(feature = "p2p")),
    ] {
        if compiled {
            modules.push(module);
        }
    }
    let contract = option_env!("MP_CONTRACT_RELEASE_ID")
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("dev-{}", mp_contract::CONTRACT_HASH));
    for module in &modules {
        let name = format!("{module}.__hello");
        let mut hello = success(module, "__hello");
        hello["platform"] = json!("ios");
        hello["modules"] = json!(modules);
        hello["contract_release_id"] = json!(contract);
        assert_eq!(invoke(module, &name, &first).unwrap(), hello);
        hello["capabilities"] = json!(["store"]);
        assert_eq!(invoke(module, &name, &second).unwrap(), hello);
    }
    let event = "MPUpdate.getLaunchInfo";
    let mut expected = success("MPUpdate", "getLaunchInfo");
    assert_eq!(invoke("MPUpdate", event, &first).unwrap(), expected);
    expected["version_code"] = json!(2);
    expected["version_name"] = json!("2.0.0");
    expected["scene"] = json!(1211);
    assert_eq!(invoke("MPUpdate", event, &second).unwrap(), expected);
    assert_eq!(
        invoke("MPUpdate", event, &legacy)
            .unwrap_err()
            .to_failure_body(event),
        fixture_failure(&catalog, "launch_info_unavailable", event)
    );
    fixture
        .sdk
        .close_launch_ticket(&first, &fixture.app_id)
        .unwrap();
    assert_eq!(
        invoke("MPUpdate", event, &first).unwrap_err().error_code(),
        1302
    );
}

/// Compares all pending routes with the versioned fixture and checks the gate order.
#[tokio::test]
async fn should_enforce_catalog_feature_and_capability_gates_after_ticket_validation() {
    use mp_sdk_core::bridge::qualified_bridge_event;

    let sample: Value =
        serde_json::from_str(include_str!("../../tests/bridge-fixtures/catalog.json")).unwrap();
    let fixture = AppBindingFixture::new().await;
    let approved = [
        "file",
        "media",
        "animation",
        "store",
        "request",
        "im",
        "p2p",
    ];
    let ticket = fixture.authorize_with_capabilities(true, &approved).await;
    let restricted = fixture.authorize_with_capabilities(false, &[]).await;
    let media_only = fixture.authorize_with_capabilities(false, &["media"]).await;
    let request_frame = |ticket: &str, mut request: Value| {
        let mut envelope = sample["envelope"].clone();
        envelope["ticket"] = json!(ticket);
        envelope["appId"] = json!(fixture.app_id);
        request["__mp"] = envelope;
        request.to_string()
    };
    let frame = |ticket: &str| request_frame(ticket, json!({}));
    let expected_failure = |name: &str, event: &str| fixture_failure(&sample, name, event);
    // Resolve feature availability independently from the generated Rust events.
    let compiled = |feature: &Value| match feature.as_str() {
        None | Some("updates") => true,
        Some("file") => cfg!(feature = "file"),
        Some("media") => cfg!(feature = "media"),
        Some("animation") => cfg!(feature = "animation"),
        Some("store") => cfg!(feature = "store"),
        Some("request") => cfg!(feature = "request"),
        Some("im") => cfg!(feature = "im"),
        Some("im-group") => cfg!(feature = "im-group"),
        Some("p2p") => cfg!(feature = "p2p"),
        other => panic!("unexpected fixture feature {other:?}"),
    };
    let app = Some(fixture.app_id.as_str());
    let mut checked = 0;
    for module in sample["modules"].as_array().unwrap() {
        let module_name = module["module"].as_str().unwrap();
        for event in module["events"].as_array().unwrap() {
            let short = event["event"].as_str().unwrap();
            let qualified = format!("{module_name}.{short}");
            let name = qualified_bridge_event(&qualified);
            assert_eq!(name, qualified);
            let request = &event["request"];
            let rejected_ticket = if request.is_null() {
                fixture
                    .sdk
                    .bridge_subscribe(module_name, "missing", app)
                    .err()
                    .unwrap()
            } else {
                fixture
                    .sdk
                    .bridge_invoke_async(
                        module_name,
                        name,
                        &request_frame("missing", request.clone()),
                        app,
                    )
                    .await
                    .unwrap_err()
            };
            let mut body = expected_failure("ticket_mismatch", name);
            if request.is_null() {
                body["request_id"] = Value::Null;
            }
            assert_eq!(rejected_ticket.to_failure_body(name), body, "{name}");
            checked += 1;

            if event["implemented"] == true {
                continue;
            }
            let available = compiled(&module["feature"]) && compiled(&event["feature"]);
            let expected = if available {
                "not_implemented"
            } else {
                "surface_disabled"
            };
            let result = if request.is_null() {
                fixture
                    .sdk
                    .bridge_subscribe(module_name, &ticket, app)
                    .err()
                    .unwrap()
            } else {
                fixture
                    .sdk
                    .bridge_invoke_async(
                        module_name,
                        name,
                        &request_frame(&ticket, request.clone()),
                        app,
                    )
                    .await
                    .unwrap_err()
            };
            let mut body = expected_failure(expected, name);
            if request.is_null() {
                body["request_id"] = Value::Null;
            }
            assert_eq!(result.to_failure_body(name), body, "{name}");
        }
    }
    assert!(checked > 0, "catalog must exercise the native bridge");

    let upload = |ticket| {
        fixture
            .sdk
            .bridge_invoke("MPFile", "MPFile.upload", &frame(ticket), app)
            .unwrap_err()
            .to_failure_body("MPFile.upload")
    };
    assert_eq!(
        upload("missing"),
        expected_failure("ticket_mismatch", "MPFile.upload")
    );
    let expected = if cfg!(feature = "file") {
        "capability_missing"
    } else {
        "surface_disabled"
    };
    assert_eq!(
        upload(&restricted),
        expected_failure(expected, "MPFile.upload")
    );

    let hello = fixture
        .sdk
        .bridge_invoke("MPFile", "MPFile.__hello", &frame(&restricted), app);
    if cfg!(feature = "file") {
        let result = hello.unwrap();
        assert_eq!(result["capabilities"], json!([]));
        assert_eq!(result["errMsg"], "MPFile.__hello:ok");
    } else {
        assert_eq!(
            hello.unwrap_err().to_failure_body("MPFile.__hello"),
            expected_failure("surface_disabled", "MPFile.__hello")
        );
    }

    let animation = fixture
        .sdk
        .bridge_invoke("MPMedia", "MPMedia.animationLoad", &frame(&media_only), app)
        .unwrap_err();
    let mut body = if cfg!(all(feature = "media", feature = "animation")) {
        let mut expected = expected_failure("capability_missing", "MPMedia.animationLoad");
        expected["details"]["capability"] = json!("animation");
        expected["errMsg"] = json!("MPMedia.animationLoad:fail capability not declared: animation");
        expected
    } else {
        expected_failure("surface_disabled", "MPMedia.animationLoad")
    };
    assert_eq!(animation.to_failure_body("MPMedia.animationLoad"), body);

    let restricted_stream = fixture
        .sdk
        .bridge_subscribe("MPFile", &restricted, app)
        .err()
        .unwrap();
    let expected = if cfg!(feature = "file") {
        "capability_missing"
    } else {
        "surface_disabled"
    };
    body = expected_failure(expected, "MPFile.onEvent");
    body["request_id"] = Value::Null;
    assert_eq!(restricted_stream.to_failure_body("MPFile.onEvent"), body);

    let unknown = fixture
        .sdk
        .bridge_invoke("MPFile", "upload", &frame(&ticket), app)
        .unwrap_err();
    assert_eq!(
        unknown.to_failure_body("MPBridge.unknown"),
        expected_failure("unknown_event", "MPBridge.unknown")
    );

    let over_limit = " ".repeat(512 * 1024 + 1);
    let bounded = fixture
        .sdk
        .bridge_invoke("MPStore", "MPStore.set", &over_limit, app)
        .unwrap_err();
    assert_eq!(
        bounded.to_failure_body("MPStore.set"),
        expected_failure("payload_too_large", "MPStore.set")
    );

    let event = "MPAuth.__hello";
    let mut legacy: Value = serde_json::from_str(&frame(&ticket)).unwrap();
    legacy["__mp"]["v"] = json!(0);
    assert_eq!(
        fixture
            .sdk
            .bridge_invoke("MPAuth", event, &legacy.to_string(), app)
            .unwrap_err()
            .to_failure_body(event),
        expected_failure("bridge_too_old", event)
    );
}

/// A bound app applies the signed launch allowlist before sending one developer request.
#[cfg(feature = "request")]
#[tokio::test]
async fn should_return_9001_from_the_bound_request_when_tls_is_unavailable() {
    use mp_sdk_core::{app_session::BindOptions, trusted_request::TrustedRequest};

    // given
    let developer = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = developer.local_addr().unwrap().port();
    let mut fixture = AppBindingFixture::new().await;
    fixture.request_domains.push(format!("localhost:{port}"));
    let ticket = fixture
        .authorize_with_capabilities(true, &["request"])
        .await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let ((), app) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            fixture.reply_to_binding(
                "200 OK",
                json!({"code": 0, "data": {
                    "device_session": device.expose(), "expires_in": 86400, "user_ref": fixture.user_ref
                }}),
            ),
            fixture.sdk.bind_app(
                &fixture.app_id,
                BindOptions {
                    launch_ticket: &ticket,
                    host_user_token: Some(fixture.host_user.expose()),
                },
            ),
        )
    })
    .await
    .unwrap();
    let app = app.unwrap();
    let request = |url| TrustedRequest {
        url,
        method: reqwest::Method::POST,
        headers: reqwest::header::HeaderMap::new(),
        body: Some(b"once".to_vec()),
        timeout: Duration::from_secs(2),
    };

    // when
    let blocked = app
        .trusted_request(
            request(format!("https://localhost:{port}/")),
            Some(&["unknown"]),
        )
        .await
        .unwrap_err();
    let attempt = async {
        let (mut stream, _) = developer.accept().await.unwrap();
        assert_eq!(stream.read_u8().await.unwrap(), 0x16, "TLS ClientHello");
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(
            app.trusted_request(request(format!("https://localhost:{port}/")), None),
            attempt,
        )
    })
    .await
    .unwrap();

    // then
    assert_eq!(blocked.error_code(), 3412);
    assert_eq!(result.unwrap_err().error_code(), 9001);
    assert_eq!(
        app.trusted_request(request("https://localhost/".into()), Some(&["openid"]))
            .await
            .unwrap_err()
            .error_code(),
        3416
    );
    let rid = uuid::Uuid::now_v7();
    let bridge = |url: String, headers: serde_json::Value| {
        json!({
            "__mp": {"v": 1, "appId": fixture.app_id, "ticket": ticket, "rid": rid},
            "url": url, "method": "POST", "headers": headers,
            "data": {"body": "once"}, "timeout_ms": 2000,
        })
        .to_string()
    };
    let denied = fixture
        .sdk
        .bridge_invoke_async(
            "MPRequest",
            "MPRequest.request",
            &bridge("https://localhost/".into(), json!({})),
            Some(&fixture.app_id),
        )
        .await
        .unwrap_err();
    let catalog: Value =
        serde_json::from_str(include_str!("../../tests/bridge-fixtures/catalog.json")).unwrap();
    let mut expected = fixture_failure(&catalog, "manifest_domain_denied", "MPRequest.request");
    expected["request_id"] = json!(rid);
    assert_eq!(denied.to_failure_body("MPRequest.request"), expected);
    let url = format!("https://localhost:{port}/");
    let bad_headers = fixture
        .sdk
        .bridge_invoke_async(
            "MPRequest",
            "MPRequest.request",
            &bridge(url.clone(), json!({"Authorization": "denied"})),
            Some(&fixture.app_id),
        )
        .await
        .unwrap_err();
    assert_eq!(bad_headers.error_code(), 1001);
    let payload = bridge(url, json!({}));
    let routed = fixture.sdk.bridge_invoke_async(
        "MPRequest",
        "MPRequest.request",
        &payload,
        Some(&fixture.app_id),
    );
    let (routed, ()) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(routed, async {
            let (mut stream, _) = developer.accept().await.unwrap();
            assert_eq!(
                stream.read_u8().await.unwrap(),
                0x16,
                "bridge TLS ClientHello"
            );
        })
    })
    .await
    .unwrap();
    let failure = routed.unwrap_err().to_failure_body("MPRequest.request");
    assert_eq!(failure["code"], 9001);
    assert_eq!(failure["error_key"], "sdk.network_unreachable");
    assert_eq!(failure["request_id"], json!(rid));
    assert_eq!(failure["retryable"], true);
    let mut timeout_request: Value =
        serde_json::from_str(&bridge(format!("https://localhost:{port}/"), json!({}))).unwrap();
    timeout_request["timeout_ms"] = json!(250);
    let timeout_request = timeout_request.to_string();
    let expires = fixture.sdk.bridge_invoke_async(
        "MPRequest",
        "MPRequest.request",
        &timeout_request,
        Some(&fixture.app_id),
    );
    let hold_tls_open = async {
        let (mut stream, _) = developer.accept().await.unwrap();
        assert_eq!(stream.read_u8().await.unwrap(), 0x16);
        tokio::time::sleep(Duration::from_millis(500)).await;
        drop(stream);
    };
    let (expired, ()) = tokio::time::timeout(Duration::from_secs(4), async {
        tokio::join!(expires, hold_tls_open)
    })
    .await
    .unwrap();
    let failure = expired.unwrap_err().to_failure_body("MPRequest.request");
    assert_eq!(failure["code"], 9002);
    assert_eq!(failure["error_key"], "sdk.timeout");
    assert_eq!(failure["retryable"], true);
    let task_id = uuid::Uuid::now_v7();
    let mut pending: serde_json::Value =
        serde_json::from_str(&bridge(format!("https://localhost:{port}/"), json!({}))).unwrap();
    pending["task_id"] = json!(task_id);
    let pending = pending.to_string();
    let send = fixture.sdk.bridge_invoke_async(
        "MPRequest",
        "MPRequest.request",
        &pending,
        Some(&fixture.app_id),
    );
    let abort = async {
        let (mut stream, _) = developer.accept().await.unwrap();
        assert_eq!(
            stream.read_u8().await.unwrap(),
            0x16,
            "active request TLS ClientHello"
        );
        let cancellation = json!({
            "__mp": {"v": 1, "appId": fixture.app_id, "ticket": ticket, "rid": uuid::Uuid::now_v7()},
            "task_id": task_id,
        });
        let reply = fixture
            .sdk
            .bridge_invoke(
                "MPRequest",
                "MPRequest.abort",
                &cancellation.to_string(),
                Some(&fixture.app_id),
            )
            .unwrap();
        assert_eq!(reply, json!({}));
    };
    let (cancelled, ()) =
        tokio::time::timeout(Duration::from_secs(4), async { tokio::join!(send, abort) })
            .await
            .unwrap();
    assert_eq!(cancelled.unwrap_err().error_code(), 9003);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), developer.accept())
            .await
            .is_err()
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), fixture.server.accept())
            .await
            .is_err()
    );
}

/// The real bridge intake checks the signed launch ticket and the host's container identity.
#[tokio::test]
async fn should_authorize_only_the_current_bridge_launch_and_redact_ticket_rejections() {
    #[derive(Clone, Default)]
    struct Logs(Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for Logs {
        /// Captures the emitted security record without writing secrets to the console.
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        /// Captured records already reside in memory.
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let fixture = AppBindingFixture::new().await;
    let other_instance = AppBindingFixture::new().await;
    let ticket = fixture.authorize(true).await;
    let other_app = PublicIdKind::MiniApp.encode(599);
    let request_id = uuid::Uuid::now_v7();
    let request = |app_id: &str| {
        json!({
            "__mp":{"v":1,"appId":app_id,"ticket":ticket,"rid":request_id},
            "session_id":"example"
        })
        .to_string()
    };
    let data = request(&fixture.app_id);
    for platform_app in [Some(fixture.app_id.as_str()), None] {
        let accepted = fixture
            .sdk
            .authorize_bridge_call(&data, platform_app)
            .unwrap();
        assert_eq!(accepted.policy.namespace.app_id(), fixture.app_id);
        assert_eq!(accepted.policy.capabilities, ["im"]);
        assert_eq!(accepted.request_id, request_id);
        assert_eq!(
            accepted.parameters,
            serde_json::Map::from_iter([("session_id".to_owned(), json!("example"))])
        );
    }

    let logs = Logs::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let forged = request(&other_app);
        let assert_ticket_rejected =
            |sdk: &mp_sdk_core::MpSdk, input: &str, platform_app_id: Option<&str>| {
                let failure = sdk
                    .authorize_bridge_call(input, platform_app_id)
                    .err()
                    .unwrap();
                assert_eq!(
                    failure.to_failure_body("MPUpdate.watch"),
                    json!({
                        "errCode":1302, "errMsg":"MPUpdate.watch:fail ticket mismatch",
                        "code":1302, "error_key":"error.tenant.access_denied", "request_id":request_id,
                        "retryable":false, "details":{"reason":"ticket_mismatch"}
                    })
                );
            };
        assert_ticket_rejected(&fixture.sdk, &data, Some(&other_app));
        assert_ticket_rejected(&fixture.sdk, &forged, Some(&other_app));
        assert_ticket_rejected(&other_instance.sdk, &data, None);
        fixture
            .sdk
            .close_launch_ticket(&ticket, &fixture.app_id)
            .unwrap();
        assert_ticket_rejected(&fixture.sdk, &data, Some(&fixture.app_id));
    });
    let records = logs.0.lock().unwrap();
    let text = std::str::from_utf8(&records).unwrap();
    assert_eq!(text.matches("launch ticket rejected").count(), 4);
    assert!(!text.contains("mplt_"));
}

/// The bridge rejects invalid ticket authority before dispatching a watch.
#[tokio::test]
async fn should_validate_the_launch_ticket_before_bridge_watch_dispatch() {
    let fixture = AppBindingFixture::new().await;
    let missing = fixture
        .sdk
        .bridge_invoke("MPUpdate", "MPUpdate.watch", "{}", None);
    assert_eq!(missing.unwrap_err().error_code(), 1302);
}

/// Rejects disallowed virtual paths before any file handler can use them.
#[cfg(feature = "file")]
#[tokio::test]
async fn should_check_virtual_paths_after_ticket_and_capability_gates() {
    let fixture = AppBindingFixture::new().await;
    let ticket = fixture
        .authorize_with_capabilities(true, &["file", "media", "store"])
        .await;
    let restricted = fixture.authorize_with_capabilities(false, &[]).await;
    let other_app = PublicIdKind::MiniApp.encode(999);
    let invoke = |ticket: &str, event: &'static str, args: Value| {
        let mut frame = args;
        frame["__mp"] = json!({"v":1, "appId":fixture.app_id, "ticket":ticket,
            "rid":"0193fc00-0000-7000-8000-000000000001"});
        fixture
            .sdk
            .bridge_invoke(
                event.split_once('.').unwrap().0,
                event,
                &frame.to_string(),
                Some(&fixture.app_id),
            )
            .unwrap_err()
            .to_failure_body(event)
    };
    let upload = "MPFile.upload";
    let catalog: Value =
        serde_json::from_str(include_str!("../../tests/bridge-fixtures/catalog.json")).unwrap();
    let expected = fixture_failure(&catalog, "invalid_virtual_path", upload);
    for path in [
        "/tmp/private.png",
        "C:/private.png",
        "difile:///tmp/private.png",
        "difile://usr/../private.png",
        "difile://tmp/%2e%2E/private.png",
        "difile://tmp/%252e%252e/private.png",
        "difile://tmp/one%2ftwo.png",
        "difile://tmp/one\\two.png",
        "difile://tmp//private.png",
        "difile://tmp/%00private.png",
        "difile://tmp/private.png?root=usr",
        &format!("difile://usr/{other_app}/private.png"),
        &format!(
            "difile://usr/{}/private.png",
            other_app.to_ascii_lowercase()
        ),
    ] {
        let body = invoke(&ticket, upload, json!({"path":path}));
        assert_eq!(body, expected, "{path}");
        assert!(!body.to_string().contains(path));
    }
    for path in [
        "difile://tmp/hello%20world.png",
        "difile://usr/图片.png",
        "difile://temporary.png",
        "difile://tmp/mp_app_avatar.png",
    ] {
        assert_eq!(invoke(&ticket, upload, json!({"path":path}))["code"], 9012);
    }
    assert_eq!(
        invoke("invalid", upload, json!({"path":"/private"}))["code"],
        1302
    );
    assert_eq!(
        invoke(&restricted, upload, json!({"path":"/private"}))["code"],
        3004
    );
    let download = "MPFile.download";
    let url = "https://files.example/file.png";
    assert_eq!(
        invoke(&ticket, download, json!({"url":url,"to":"/private"}))["code"],
        1103
    );
    assert_eq!(invoke(&ticket, download, json!({"url":url}))["code"], 9012);
    assert_eq!(invoke(&ticket, upload, json!({"path":1}))["code"], 1001);
    #[cfg(feature = "media")]
    assert_eq!(
        invoke(&ticket, "MPMedia.compressImage", json!({"path":"/private"}))["code"],
        1103
    );
    #[cfg(feature = "store")]
    assert_eq!(
        invoke(
            &ticket,
            "MPStore.set",
            json!({"key":"example","value":{"path":"/private"}})
        )["code"],
        9012
    );
}

/// The configured host scheme replaces the default for this SDK instance.
#[cfg(feature = "file")]
#[tokio::test]
async fn should_use_the_host_virtual_file_prefix() {
    let fixture = AppBindingFixture::with_virtual_file_prefix("  Fixture+File://  ").await;
    let ticket = fixture.authorize_with_capabilities(true, &["file"]).await;
    for (path, code) in [
        ("fixture+file://tmp/test.png", 9012),
        ("difile://tmp/test.png", 1103),
    ] {
        let frame = json!({"__mp":{"v":1, "appId":fixture.app_id, "ticket":ticket,
            "rid":"0193fc00-0000-7000-8000-000000000001"}, "path":path});
        let result = fixture.sdk.bridge_invoke(
            "MPFile",
            "MPFile.upload",
            &frame.to_string(),
            Some(&fixture.app_id),
        );
        assert_eq!(result.unwrap_err().error_code(), code);
    }
}

/// Recognizes the public group-open operation and applies the independent group feature gate.
#[tokio::test]
async fn should_gate_bridge_group_open_before_dispatch() {
    let fixture = AppBindingFixture::new().await;
    let ticket = fixture.authorize_with_capabilities(true, &["im"]).await;
    let event = "MPIM.groupOpen";
    let frame = json!({"__mp":{"v":1,"appId":fixture.app_id,"ticket":ticket,
        "rid":"0193fc00-0000-7000-8000-000000000001"},"group_id":"group_fixture"});
    let failure = fixture
        .sdk
        .bridge_invoke("MPIM", event, &frame.to_string(), Some(&fixture.app_id))
        .unwrap_err()
        .to_failure_body(event);
    let reason = if cfg!(feature = "im-group") {
        "not_implemented"
    } else {
        "not_compiled"
    };
    assert_eq!(failure["code"], 9012);
    assert_eq!(failure["details"]["reason"], reason);
}

/// Bridge watches are owned by one bound ticket even across containers of the same app.
#[tokio::test]
async fn should_isolate_and_cancel_readiness_watches_in_the_host_bridge() {
    use mp_sdk_core::{app_session::BindOptions, bridge::BridgeEvent, readiness::ReadinessEvent};

    let fixture = AppBindingFixture::new().await;
    let first = fixture.authorize(true).await;
    let second = fixture.authorize(false).await;
    let unbound = fixture.authorize(false).await;
    let request = |ticket: &str, sub: Option<&str>| {
        let mut payload = json!({"__mp":{
            "v":1, "appId":fixture.app_id, "ticket":ticket, "rid":uuid::Uuid::now_v7()
        }});
        if let Some(sub) = sub {
            payload["sub"] = json!(sub);
        }
        payload.to_string()
    };
    let invoke = |event: &str, ticket: &str, sub: Option<&str>, caller: Option<&str>| {
        fixture
            .sdk
            .bridge_invoke("MPUpdate", event, &request(ticket, sub), caller)
    };
    let app = Some(fixture.app_id.as_str());
    let event = "MPUpdate.watch";
    let payload = json!({"__mp":{
        "v":1, "appId":fixture.app_id, "ticket":first,
        "rid":"0193fc00-0000-7000-8000-000000000001"
    }});
    let catalog: Value =
        serde_json::from_str(include_str!("../../tests/bridge-fixtures/catalog.json")).unwrap();
    assert_eq!(
        fixture
            .sdk
            .bridge_invoke("MPUpdate", event, &payload.to_string(), app)
            .unwrap_err()
            .to_failure_body(event),
        fixture_failure(&catalog, "account_not_bound", event)
    );
    let mapping = Some(fixture.host_user.expose());
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let ((), first_session) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
                "device_session":device.expose(), "expires_in":86400, "user_ref":fixture.user_ref
            }})),
            fixture.sdk.bind_app(&fixture.app_id, BindOptions { launch_ticket: &first, host_user_token: mapping }),
        )
    }).await.unwrap();
    let first_session = first_session.unwrap();
    let second_session = fixture
        .sdk
        .bind_app(
            &fixture.app_id,
            BindOptions {
                launch_ticket: &second,
                host_user_token: mapping,
            },
        )
        .await
        .unwrap();
    let foreign = PublicIdKind::MiniApp.encode(559);
    assert_eq!(
        invoke("MPUpdate.watch", &first, None, Some(&foreign))
            .unwrap_err()
            .error_code(),
        1302
    );
    let mut forged: Value = serde_json::from_str(&request(&first, None)).unwrap();
    forged["__mp"]["appId"] = json!(foreign);
    assert_eq!(
        fixture
            .sdk
            .bridge_invoke("MPUpdate", "MPUpdate.watch", &forged.to_string(), app)
            .unwrap_err()
            .error_code(),
        1302,
    );
    assert_eq!(
        invoke("MPUpdate.watch", &unbound, None, app)
            .unwrap_err()
            .error_code(),
        9011
    );
    assert_eq!(
        fixture
            .sdk
            .bridge_subscribe("MPUpdate", &first, app)
            .err()
            .unwrap()
            .error_code(),
        9012
    );

    let watch = |ticket: &str| {
        invoke("MPUpdate.watch", ticket, None, app).unwrap()["sub"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let first_watch = watch(&first);
    let first_extra = watch(&first);
    let second_watch = watch(&second);
    invoke("MPUpdate.unwatch", &second, Some(&first_watch), app).unwrap();

    let expect = |sub: &str, vector| BridgeEvent::Event {
        sub: sub.to_owned(),
        seq: 1,
        payload: ReadinessEvent::Readiness { vector },
    };
    let mut first_events = fixture
        .sdk
        .bridge_subscribe("MPUpdate", &first, app)
        .unwrap();
    let mut second_events = fixture
        .sdk
        .bridge_subscribe("MPUpdate", &second, None)
        .unwrap();
    let first_frame = first_events.next().await;
    assert_eq!(
        first_frame,
        Some(expect(&first_watch, first_session.readiness().unwrap()))
    );
    assert_eq!(
        serde_json::to_value(first_frame).unwrap()["payload"]["kind"],
        "readiness"
    );
    assert_eq!(
        first_events.next().await,
        Some(expect(&first_extra, first_session.readiness().unwrap()))
    );
    assert_eq!(
        second_events.next().await,
        Some(expect(&second_watch, second_session.readiness().unwrap()))
    );

    for _ in 0..2 {
        invoke("MPUpdate.unwatch", &first, Some(&first_extra), app).unwrap();
    }
    fixture
        .sdk
        .close_launch_ticket(&first, &fixture.app_id)
        .unwrap();
    assert_eq!(
        first_events.next().await,
        Some(BridgeEvent::End { sub: first_watch })
    );
    assert_eq!(first_events.next().await, None);
    assert!(
        tokio::time::timeout(Duration::from_millis(20), second_events.next())
            .await
            .is_err()
    );

    let cancel = second_events.cancellation();
    let (event, ()) = tokio::join!(second_events.next(), async {
        tokio::task::yield_now().await;
        tokio::task::spawn_blocking(move || {
            cancel();
            cancel();
        })
        .await
        .unwrap();
    });
    assert_eq!(event, None);
    assert!(fixture
        .sdk
        .bridge_subscribe("MPUpdate", &second, app)
        .is_err());
}

/// A bound container can recover on its existing host callback after delivery stalls.
#[tokio::test]
async fn should_deliver_readiness_overflow_and_resume_on_the_same_host_callback() {
    use mp_sdk_core::{app_session::BindOptions, bridge::BridgeEvent};

    let fixture = AppBindingFixture::new().await;
    let ticket = fixture.authorize(true).await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let options = BindOptions {
        launch_ticket: &ticket,
        host_user_token: Some(fixture.host_user.expose()),
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let ((), bound) = tokio::join!(
            fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
                "device_session":device.expose(), "expires_in":86400, "user_ref":fixture.user_ref
            }})),
            fixture.sdk.bind_app(&fixture.app_id, options),
        );
        bound.unwrap();

        let invoke = |event: &str, data: Value| {
            let mut request = data;
            request["__mp"] =
                json!({"v":1,"appId":fixture.app_id,"ticket":ticket,"rid":uuid::Uuid::now_v7()});
            fixture
                .sdk
                .bridge_invoke(
                    "MPUpdate",
                    event,
                    &request.to_string(),
                    Some(&fixture.app_id),
                )
                .unwrap()
        };
        let watch = || {
            invoke("MPUpdate.watch", json!({}))["sub"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let first = watch();
        fixture
            .sdk
            .bind_app(&fixture.app_id, options)
            .await
            .unwrap();
        let mut host = fixture
            .sdk
            .bridge_subscribe("MPUpdate", &ticket, Some(&fixture.app_id))
            .unwrap();
        let initial = serde_json::to_value(host.next().await).unwrap();
        assert_eq!(initial["sub"], first);
        assert_eq!(initial["seq"], 1);
        assert_eq!(initial["payload"]["vector"]["account"], "authenticated");
        for (seq, account) in [(2, "binding"), (3, "authenticated")] {
            let packet = tokio::time::timeout(Duration::from_millis(150), host.next())
                .await
                .expect("account change between watch and host attachment should be buffered");
            let packet = serde_json::to_value(packet).unwrap();
            assert_eq!(packet["sub"], first);
            assert_eq!(packet["seq"], seq);
            assert_eq!(packet["payload"]["vector"]["account"], account);
        }

        for _ in 0..128 {
            fixture
                .sdk
                .bind_app(&fixture.app_id, options)
                .await
                .unwrap();
        }
        let oldest = serde_json::to_value(host.next().await).unwrap();
        assert_eq!(oldest["sub"], first);
        assert_eq!(oldest["seq"], 4);
        assert_eq!(oldest["payload"]["vector"]["account"], "binding");
        fixture
            .sdk
            .bind_app(&fixture.app_id, options)
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(host.next().await).unwrap(),
            json!({
                "type":"error", "sub":first, "code":9015, "error_key":"sdk.event_overflow",
                "errMsg":"MPUpdate.onEvent:fail event queue overflow"
            })
        );

        invoke("MPUpdate.unwatch", json!({"sub":first}));
        let recovered = watch();
        assert_ne!(recovered, first);
        let latest = serde_json::to_value(host.next().await).unwrap();
        assert_eq!(latest["sub"], recovered);
        assert_eq!(latest["seq"], 1);
        assert_eq!(latest["payload"]["vector"]["account"], "authenticated");

        fixture
            .sdk
            .bind_app(&fixture.app_id, options)
            .await
            .unwrap();
        fixture
            .sdk
            .close_launch_ticket(&ticket, &fixture.app_id)
            .unwrap();
        assert_eq!(host.next().await, Some(BridgeEvent::End { sub: recovered }));
        assert_eq!(host.next().await, None);
    })
    .await
    .expect("bridge events should arrive and release the closed ticket");
}

/// Feature-backed subscriptions share the lifecycle while pending business methods stay gated.
#[cfg(all(feature = "file", feature = "media", feature = "p2p"))]
#[tokio::test]
async fn should_release_extension_watches_only_for_their_own_module_and_launch() {
    use mp_sdk_core::{app_session::BindOptions, bridge::BridgeEvent};

    let fixture = AppBindingFixture::new().await;
    let capabilities = ["file", "media", "p2p"];
    let first = fixture
        .authorize_with_capabilities(true, &capabilities)
        .await;
    let second = fixture
        .authorize_with_capabilities(false, &capabilities)
        .await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let app = Some(fixture.app_id.as_str());
    let bind = |ticket| {
        fixture.sdk.bind_app(
            &fixture.app_id,
            BindOptions {
                launch_ticket: ticket,
                host_user_token: Some(fixture.host_user.expose()),
            },
        )
    };
    let call = |module: &str, event: &str, ticket: &str, mut data: Value| {
        data["__mp"] =
            json!({"v":1,"appId":fixture.app_id,"ticket":ticket,"rid":uuid::Uuid::now_v7()});
        fixture
            .sdk
            .bridge_invoke(module, &format!("{module}.{event}"), &data.to_string(), app)
    };
    let watch = |module, ticket, args| {
        call(module, "watch", ticket, args).unwrap()["sub"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let attach = |module, ticket| fixture.sdk.bridge_subscribe(module, ticket, app);

    tokio::time::timeout(Duration::from_secs(10), async {
        let ((), bound) = tokio::join!(fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
            "device_session":device.expose(), "expires_in":86400, "user_ref":fixture.user_ref
        }})), bind(&first));
        bound.unwrap();
        bind(&second).await.unwrap();

        let file = watch("MPFile", &first, json!({"task_id":"task_file"}));
        let media = watch("MPMedia", &first, json!({"task_id":"task_media"}));
        let cancelled_p2p = watch("MPP2P", &first, json!({}));
        let foreign = watch("MPFile", &second, json!({"task_id":"task_file"}));
        let mut file_stream = attach("MPFile", &first).unwrap();
        let mut media_stream = attach("MPMedia", &first).unwrap();
        let mut p2p_stream = attach("MPP2P", &first).unwrap();
        let mut foreign_stream = attach("MPFile", &second).unwrap();

        for ticket in [&first, &second] {
            assert_eq!(
                call("MPMedia", "unwatch", ticket, json!({"sub":file})).unwrap(),
                json!({})
            );
        }
        assert_eq!(
            call("MPFile", "unwatch", &second, json!({"sub":file})).unwrap(),
            json!({})
        );
        let cancel = p2p_stream.cancellation();
        cancel();
        assert_eq!(p2p_stream.next().await, None);
        assert!(attach("MPP2P", &first).is_err());
        let p2p = watch("MPP2P", &first, json!({}));
        assert_ne!(p2p, cancelled_p2p);
        let mut p2p_stream = attach("MPP2P", &first).unwrap();
        cancel();

        let upload = call(
            "MPFile",
            "upload",
            &first,
            json!({"path":"difile://usr/test.txt"}),
        )
        .unwrap_err()
        .to_failure_body("MPFile.upload");
        assert_eq!(upload["details"]["reason"], "not_implemented");
        fixture
            .sdk
            .close_launch_ticket(&first, &fixture.app_id)
            .unwrap();
        for (stream, sub) in [
            (&mut file_stream, file),
            (&mut media_stream, media),
            (&mut p2p_stream, p2p),
        ] {
            assert_eq!(stream.next().await, Some(BridgeEvent::End { sub }));
            assert_eq!(stream.next().await, None);
        }
        fixture
            .sdk
            .close_launch_ticket(&second, &fixture.app_id)
            .unwrap();
        assert_eq!(
            foreign_stream.next().await,
            Some(BridgeEvent::End { sub: foreign })
        );
        assert_eq!(foreign_stream.next().await, None);
    })
    .await
    .expect("extension watches should terminate with their own launch");
}

/// A real credentials denial is sent to the IM stream for its originating launch only.
#[cfg(feature = "im")]
#[tokio::test]
async fn should_deliver_im_credentials_denial_only_to_the_originating_connection_watch() {
    use mp_sdk_core::app_session::BindOptions;

    let fixture =
        AppBindingFixture::with_builder(|builder| builder.im_wire2("mp_fixture", [24; 32])).await;
    let first = fixture.authorize(true).await;
    let second = fixture.authorize(false).await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let bind = |ticket| {
        fixture.sdk.bind_app(
            &fixture.app_id,
            BindOptions {
                launch_ticket: ticket,
                host_user_token: Some(fixture.host_user.expose()),
            },
        )
    };
    let call = |event: &str, ticket: &str, args: Value| {
        let mut request = args;
        request["__mp"] =
            json!({"v":1,"appId":fixture.app_id,"ticket":ticket,"rid":uuid::Uuid::now_v7()});
        fixture
            .sdk
            .bridge_invoke("MPIM", event, &request.to_string(), Some(&fixture.app_id))
    };
    let watch = |ticket| call("MPIM.watch", ticket, json!({}));

    let catalog: Value =
        serde_json::from_str(include_str!("../../tests/bridge-fixtures/catalog.json")).unwrap();
    let event = "MPIM.onEvent";
    tokio::time::timeout(Duration::from_secs(10), async {
        let ((), bound) = tokio::join!(fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
            "device_session":device.expose(), "expires_in":86400, "user_ref":fixture.user_ref
        }})), bind(&first));
        let bound = bound.unwrap();
        bind(&second).await.unwrap();

        let active = watch(&first).unwrap()["sub"].as_str().unwrap().to_owned();
        let other = watch(&second).unwrap()["sub"].as_str().unwrap().to_owned();
        let attach = |ticket| fixture.sdk.bridge_subscribe("MPIM", ticket, Some(&fixture.app_id)).unwrap();
        let mut stream = attach(&first);
        let mut foreign_stream = attach(&second);
        for (stream, sub) in [(&mut stream, &active), (&mut foreign_stream, &other)] {
            assert_eq!(serde_json::to_value(stream.next().await).unwrap(), json!({
                "type":"event", "sub":sub, "seq":1, "payload":{"kind":"connection", "state":"offline"}
            }));
        }
        call("MPIM.unwatch", &second, json!({"sub":active})).unwrap();

        let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).unwrap();
        let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
        let reject_credentials = || async {
            let (mut wire, headers, _) = read_request(&fixture.server, "/oauth2/im:credentials").await;
            assert!(headers["authorization"] == format!("Bearer {}", access.expose()));
            assert!(headers["x-device-session"] == device.expose());
            let mut proof_input = b"mp-im:wire2-device-key:v1\0".to_vec();
            proof_input.extend(device.hash());
            proof_input.extend(hex::decode(&headers["x-wire2-device-key"]).unwrap());
            let proof = Signature::from_slice(&hex::decode(&headers["x-wire2-device-proof"]).unwrap()).unwrap();
            fixture.signer.0.verifying_key().verify_strict(&proof_input, &proof).unwrap();
            reply(&mut wire, "403 Forbidden", json!({"code":3801,"error_key":"error.im.session","message":"private fixture denial"})).await;
        };
        let auth = async {
            let (mut wire, headers, bytes) = read_request(&fixture.server, "/oauth2/authorize").await;
            assert!(headers["authorization"] == format!("Device {}", device.expose()));
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["scope"], "im.session");
            reply(&mut wire, "200 OK", json!({"code":0,"data":{
                "status":"code", "code":code.expose(), "expires_in":60
            }})).await;
            let (mut wire, headers, bytes) = read_request(&fixture.server, "/oauth2/token").await;
            assert!(headers["authorization"] == format!("Device {}", device.expose()));
            let fields: HashMap<_, _> = url::form_urlencoded::parse(&bytes).into_owned().collect();
            assert!(fields["code"] == code.expose());
            assert_eq!(body["code_challenge"], URL_SAFE_NO_PAD.encode(Sha256::digest(&fields["code_verifier"])));
            reply(&mut wire, "200 OK", json!({"access_token":access.expose(),"token_type":"Bearer","scope":"im.session","expires_in":900})).await;

            reject_credentials().await;
        };
        let ((), denied) = tokio::join!(auth, bound.im());
        assert_eq!(denied.err().unwrap().error_code(), 3801);
        let expected_denial = |sub: &Value| {
            let mut packet = fixture_failure(&catalog, "im_session_not_allowed", event);
            packet["sub"] = sub.clone();
            packet
        };
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), expected_denial(&json!(active)));
        assert!(tokio::time::timeout(Duration::from_millis(25), foreign_stream.next()).await.is_err());

        call("MPIM.unwatch", &first, json!({"sub":active})).unwrap();
        let stalled = watch(&first).unwrap()["sub"].clone();
        // The initial snapshot plus 255 denials fills the stalled queue.
        for _ in 0..255 {
            let ((), denied) = tokio::join!(reject_credentials(), bound.im());
            assert_eq!(denied.err().unwrap().error_code(), 3801);
        }
        let neighbor = watch(&first).unwrap()["sub"].clone();
        let ((), denied) = tokio::join!(reject_credentials(), bound.im());
        assert_eq!(denied.err().unwrap().error_code(), 3801);

        let mut overflow = fixture_failure(&catalog, "event_overflow", event);
        overflow["sub"] = stalled.clone();
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), overflow);
        let mut initial = catalog["modules"].as_array().unwrap().iter()
            .find(|module| module["module"] == "MPIM").unwrap()["events"].as_array().unwrap().iter()
            .find(|entry| entry["event"] == "onEvent").unwrap()["success"].clone();
        initial["sub"] = neighbor.clone();
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), initial);
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), expected_denial(&neighbor));
        assert!(tokio::time::timeout(Duration::from_millis(25), foreign_stream.next()).await.is_err());

        assert_eq!(call("MPIM.unwatch", &first, json!({"sub":stalled})).unwrap(), json!({}));
        let recovered = watch(&first).unwrap()["sub"].clone();
        assert_ne!(recovered, stalled);
        initial["sub"] = recovered.clone();
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), initial);

        fixture.sdk.close_launch_ticket(&first, &fixture.app_id).unwrap();
        let mut ended = Vec::new();
        while let Some(packet) = stream.next().await {
            let packet = serde_json::to_value(packet).unwrap();
            assert_eq!(packet["type"], "end");
            ended.push(packet["sub"].as_str().unwrap().to_owned());
        }
        ended.sort_unstable();
        let mut expected = [neighbor.as_str().unwrap(), recovered.as_str().unwrap()];
        expected.sort_unstable();
        assert_eq!(ended, expected);
    }).await.expect("IM stream and fixture should settle");
}

/// One auth watch observes binding, issued scopes, and platform-confirmed grant revocation.
#[tokio::test]
async fn should_stream_bound_account_and_confirmed_oauth_grant_changes() {
    use mp_sdk_core::app_session::BindOptions;

    let fixture = AppBindingFixture::new().await;
    let ticket = fixture.authorize(true).await;
    let restricted = fixture
        .authorize_for_scopes(&fixture.app_id, false, &[], None, None, &["openid"])
        .await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let call = |event, ticket: &str, mut args: Value| {
        args["__mp"] =
            json!({"v":1,"appId":fixture.app_id,"ticket":ticket,"rid":uuid::Uuid::now_v7()});
        fixture
            .sdk
            .bridge_invoke("MPAuth", event, &args.to_string(), Some(&fixture.app_id))
            .unwrap()
    };
    let sub = call("MPAuth.watch", &ticket, json!({}))["sub"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut stream = fixture
        .sdk
        .bridge_subscribe("MPAuth", &ticket, Some(&fixture.app_id))
        .unwrap();
    let event = |seq, payload| json!({"type":"event","sub":sub,"seq":seq,"payload":payload});
    let change = |account_state, scopes| json!({"kind":"auth_changed","account_state":account_state,"scopes":scopes});

    tokio::time::timeout(Duration::from_secs(5), async {
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), event(1, change("unbound", json!([]))));
        let ((), session) = tokio::join!(
            fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
                "device_session":device.expose(), "expires_in":86400, "user_ref":fixture.user_ref
            }})),
            fixture.sdk.bind_app(&fixture.app_id, BindOptions {
                launch_ticket: &ticket, host_user_token: Some(fixture.host_user.expose())
            }),
        );
        let session = session.unwrap();
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), event(2, change("authenticated", json!([]))));
        fixture.sdk.bind_app(&fixture.app_id, BindOptions {
            launch_ticket: &restricted, host_user_token: Some(fixture.host_user.expose()),
        }).await.unwrap();
        let restricted_sub = call("MPAuth.watch", &restricted, json!({}))["sub"].as_str().unwrap().to_owned();
        let mut restricted_stream = fixture.sdk.bridge_subscribe("MPAuth", &restricted, Some(&fixture.app_id)).unwrap();
        assert_eq!(serde_json::to_value(restricted_stream.next().await).unwrap(), json!({"type":"event","sub":restricted_sub,"seq":1,"payload":change("authenticated", json!([]))}));

        let tokens = session.token_provider(&["offline_access", "im.session"]).unwrap();
        let code = OpaqueToken::generate(TokenPrefix::AuthorizationCode).unwrap();
        let access = OpaqueToken::generate(TokenPrefix::AccessToken).unwrap();
        let refresh = OpaqueToken::generate(TokenPrefix::RefreshToken).unwrap();
        let serve_grant = async {
            let (mut wire, headers, bytes) = read_request(&fixture.server, "/oauth2/authorize").await;
            assert!(headers["authorization"] == format!("Device {}", device.expose()));
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["scope"], "im.session offline_access");
            reply(&mut wire, "200 OK", json!({"code":0,"data":{
                "status":"code","code":code.expose(),"expires_in":60
            }})).await;
            let (mut wire, headers, bytes) = read_request(&fixture.server, "/oauth2/token").await;
            assert!(headers["authorization"] == format!("Device {}", device.expose()));
            let fields: HashMap<_, _> = url::form_urlencoded::parse(&bytes).into_owned().collect();
            assert!(fields["code"] == code.expose());
            assert_eq!(body["code_challenge"], URL_SAFE_NO_PAD.encode(Sha256::digest(&fields["code_verifier"])));
            reply(&mut wire, "200 OK", json!({
                "access_token":access.expose(),"refresh_token":refresh.expose(),"token_type":"Bearer",
                "scope":"im.session offline_access","expires_in":2
            })).await;
        };
        let ((), receipt) = tokio::join!(serve_grant, tokens.current());
        let receipt = receipt.unwrap();
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), event(3, change("authenticated", json!(["im.session", "offline_access"]))));
        assert!(tokio::time::timeout(Duration::from_millis(25), restricted_stream.next()).await.is_err());

        tokio::time::pause();
        let (expired, ()) = tokio::join!(stream.next(), async {
            tokio::task::yield_now().await;
            tokio::time::advance(Duration::from_secs(2)).await;
        });
        tokio::time::resume();
        assert_eq!(serde_json::to_value(expired).unwrap(), event(4, change("authenticated", json!([]))));

        let revoke = async {
            let (mut wire, headers, bytes) = read_request(&fixture.server, "/oauth2/token").await;
            assert!(headers["authorization"] == format!("Device {}", device.expose()));
            let fields: HashMap<_, _> = url::form_urlencoded::parse(&bytes).into_owned().collect();
            assert!(fields["refresh_token"] == refresh.expose());
            reply(&mut wire, "401 Unauthorized", json!({"code":3414,"message":"private reason"})).await;
        };
        let ((), revoked) = tokio::join!(revoke, tokens.refresh_expired(&receipt));
        assert_eq!(revoked.unwrap_err().error_code(), 3414);
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), event(5, json!({"kind":"authorization_revoked"})));
        assert!(tokio::time::timeout(Duration::from_millis(25), restricted_stream.next()).await.is_err());
        fixture.sdk.close_launch_ticket(&ticket, &fixture.app_id).unwrap();
        assert_eq!(serde_json::to_value(stream.next().await).unwrap(), json!({"type":"end","sub":sub}));
    }).await.expect("auth watch and signed fixture should settle");
}

/// Closing one launch ticket ends only that container's readiness subscription.
#[tokio::test]
async fn should_end_only_the_closed_ticket_readiness_subscription() {
    use mp_sdk_core::{
        app_session::BindOptions,
        readiness::{AccountState, ConnectionState, ImState},
    };

    let fixture = AppBindingFixture::new().await;
    let first_ticket = fixture.authorize(true).await;
    let device = OpaqueToken::generate(TokenPrefix::DeviceSession).unwrap();
    let mapping = Some(fixture.host_user.expose());
    let ((), first) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(
            fixture.reply_to_binding("200 OK", json!({"code":0,"data":{
                "device_session":device.expose(), "expires_in":86400, "user_ref":fixture.user_ref
            }})),
            fixture.sdk.bind_app(&fixture.app_id, BindOptions {
                launch_ticket: &first_ticket,
                host_user_token: mapping,
            })
        )
    })
    .await
    .unwrap();
    let first = first.unwrap();
    let second_ticket = fixture.authorize(false).await;
    let second = fixture
        .sdk
        .bind_app(
            &fixture.app_id,
            BindOptions {
                launch_ticket: &second_ticket,
                host_user_token: mapping,
            },
        )
        .await
        .unwrap();
    assert_eq!(first.epoch(), second.epoch());
    let mut first_events = first.subscribe_readiness().unwrap();
    let mut second_events = second.subscribe_readiness().unwrap();
    let initial = second_events.current().unwrap();
    assert_eq!(initial.account, AccountState::Authenticated);
    assert_eq!(
        (initial.connection, initial.im),
        (ConnectionState::Offline, ImState::Disabled)
    );
    #[cfg(feature = "im")]
    assert_eq!(second.im().await.err().unwrap().error_code(), 9012);

    let (ended, ()) = tokio::join!(
        tokio::time::timeout(Duration::from_secs(1), first_events.next()),
        async {
            tokio::task::yield_now().await;
            fixture
                .sdk
                .close_launch_ticket(&first_ticket, &fixture.app_id)
                .unwrap();
        },
    );
    assert_eq!(ended.unwrap().unwrap_err().error_code(), 1302);
    assert_eq!(second_events.current().unwrap(), initial);
    assert!(
        tokio::time::timeout(Duration::from_millis(20), second_events.next())
            .await
            .is_err()
    );
    fixture.sdk.unbind_app(&fixture.app_id, true).await.unwrap();
    assert_eq!(second_events.next().await.unwrap_err().error_code(), 9010);
}
