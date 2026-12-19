//! Native RequestClient contract against the serving issuer and a local HTTPS developer.

use actix_web::{
    dev::ServerHandle,
    http::header::{AUTHORIZATION, COOKIE},
    web, App, HttpRequest, HttpResponse, HttpServer,
};
use diesel::{sql_types::Text, RunQueryDsl};
use ed25519_dalek::SigningKey;
use mp_sdk_ffi::{
    AuthPrompt, ConsentCallback, ConsentDecision, ConsentPrompt, MpConfig, MpSdkBuilder,
    NativeLoginIdKind, NativeOtpPurpose, PlatformConsentUi, TrustedRequestHeader,
    TrustedRequestMethod, TrustedRequestOptions,
};
use std::{
    io::BufReader,
    net::TcpListener,
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use super::{FixtureSigner, NativeAccountStack, CONTACT, PASSWORD};

const TLS_ENV: &str = "MP_TEST_NATIVE_REQUEST_TLS";
const REQUEST_SCOPE: &str = "file.read";
const REQUEST_BODY: &[u8] = &[0, 17, 255];
const RESPONSE_BODY: &[u8] = &[0, 42, 255];

struct AllowRequestScope;

impl PlatformConsentUi for AllowRequestScope {
    /// Approves the application's catalogued permission for the request fixture.
    fn show_consent(&self, prompt: ConsentPrompt, callback: Arc<ConsentCallback>) {
        let granted_scopes: Vec<_> = prompt.scopes.into_iter().map(|scope| scope.scope).collect();
        assert_eq!(granted_scopes, [REQUEST_SCOPE]);
        callback.complete(ConsentDecision::Approve { granted_scopes });
    }
}

/// Starts a loopback HTTPS service that checks the body, repeated headers and bearer policy.
fn start_developer(tls: &Path) -> (u16, ServerHandle, Arc<AtomicUsize>) {
    let mut cert = BufReader::new(std::fs::File::open(tls.join("cert.pem")).unwrap());
    let mut key = BufReader::new(std::fs::File::open(tls.join("tls.key")).unwrap());
    let tls = rustls::ServerConfig::builder_with_provider(
        rustls::crypto::aws_lc_rs::default_provider().into(),
    )
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        rustls_pemfile::certs(&mut cert)
            .collect::<Result<Vec<_>, _>>()
            .unwrap(),
        rustls_pemfile::private_key(&mut key).unwrap().unwrap(),
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let server = HttpServer::new(move || {
        App::new().app_data(web::Data::new(count.clone())).route(
            "/{kind}",
            web::post().to(
                |request: HttpRequest, body: web::Bytes, calls: web::Data<Arc<AtomicUsize>>| async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    assert_eq!(body.as_ref(), REQUEST_BODY);
                    let values: Vec<_> = request
                        .headers()
                        .get_all("x-native-test")
                        .map(|value| value.to_str().unwrap())
                        .collect();
                    assert_eq!(values, ["first", "second"]);
                    assert!(!request.headers().contains_key(COOKIE));
                    let mut response = match request.path() {
                        "/anonymous" => {
                            assert!(!request.headers().contains_key(AUTHORIZATION));
                            HttpResponse::Accepted()
                        }
                        "/bearer" => {
                            let authorization = request.headers().get(AUTHORIZATION).unwrap().to_str().unwrap();
                            assert!(authorization.starts_with("Bearer mpat_"));
                            HttpResponse::Conflict()
                        }
                        "/redirect" => {
                            let mut redirect = HttpResponse::TemporaryRedirect();
                            redirect.insert_header(("location", "/must-not-follow"));
                            redirect
                        }
                        other => panic!("unexpected developer request path {other}"),
                    };
                    response
                        .append_header(("x-native-result", "one"))
                        .append_header(("x-native-result", "two"))
                        .body(RESPONSE_BODY)
                },
            ),
        )
    })
    .workers(1)
    .listen_rustls_0_23(listener, tls)
    .unwrap()
    .run();
    let handle = server.handle();
    actix_web::rt::spawn(server);
    (port, handle, calls)
}

/// Creates a binary POST with optional SDK-owned bearer scopes.
fn options(url: String, token_scopes: Option<Vec<String>>) -> TrustedRequestOptions {
    TrustedRequestOptions {
        url,
        method: TrustedRequestMethod::Post,
        headers: vec![
            TrustedRequestHeader {
                name: "X-Native-Test".into(),
                value: b"first".to_vec(),
            },
            TrustedRequestHeader {
                name: "x-native-test".into(),
                value: b"second".to_vec(),
            },
        ],
        body: Some(REQUEST_BODY.to_vec()),
        timeout_ms: 5_000,
        token_scopes,
    }
}

/// Sends through the native ABI with a real signed launch and checks fail-closed admission.
#[actix_web::test]
async fn should_execute_trusted_https_requests_through_the_native_binding() {
    let Some(tls) = std::env::var_os(TLS_ENV) else {
        super::run_with_test_tls(
            "native_account_live::request::should_execute_trusted_https_requests_through_the_native_binding",
            TLS_ENV,
        )
        .await;
        return;
    };
    let (port, developer, calls) = start_developer(Path::new(&tls));
    let mut stack = NativeAccountStack::start().await;
    diesel::sql_query(
        "WITH app AS (
          UPDATE mp_miniapp.miniapp SET capabilities=capabilities || '[\"request\"]'::jsonb,
            approved_scopes=array_append(approved_scopes, $3)
            WHERE app_id=$1 RETURNING tenant_id, id, app_id
        )
        INSERT INTO mp_auth.oauth_client (tenant_id, miniapp_id, environment, client_id, allowed_domains)
        SELECT tenant_id, id, 'production', app_id,
               jsonb_build_object('request', jsonb_build_array($2::text)) FROM app",
    )
    .bind::<Text, _>(&stack.app_ref)
    .bind::<Text, _>(format!("localhost:{port}"))
    .bind::<Text, _>(REQUEST_SCOPE)
    .execute(&mut stack.admin)
    .unwrap();

    let signer = SigningKey::from_bytes(&[0x59; 32]);
    let builder = MpSdkBuilder::for_native_account(
        MpConfig {
            host_key: stack.credential.host_key.clone(),
            host_secret: stack.credential.secret.as_str().to_owned(),
            base_url: stack.origin.clone(),
            auth_issuer: Some(stack.auth_origin.clone()),
            storage_root: stack
                .directory
                .path()
                .join("request-sdk")
                .display()
                .to_string(),
            device_id: "native-request-device".into(),
            platform: "ios".into(),
            device_public_key: signer.verifying_key().to_bytes().to_vec(),
            virtual_file_prefix: None,
            im: None,
        },
        Arc::new(FixtureSigner(signer)),
    )
    .unwrap();
    builder.set_consent_ui(Arc::new(AllowRequestScope)).unwrap();
    let sdk = builder.build().await.unwrap();
    sdk.request_native_otp(CONTACT.into(), NativeOtpPurpose::Register)
        .await
        .unwrap();
    let code = stack.next_code().await;
    sdk.register_native_account(
        CONTACT.into(),
        NativeLoginIdKind::Email,
        PASSWORD.into(),
        code.as_str().into(),
    )
    .await
    .unwrap();
    let launch = sdk.prepare_launch(stack.app_ref.clone()).await.unwrap();
    let session = sdk
        .bind_native_app(stack.app_ref.clone(), launch.ticket.unwrap())
        .await
        .unwrap();
    let client = session.request().unwrap();
    let url = |path| format!("https://localhost:{port}/{path}");
    let response = client.send(options(url("anonymous"), None)).await.unwrap();
    assert_eq!(response.status_code, 202);
    assert_eq!(response.body, RESPONSE_BODY);
    let headers: Vec<_> = response
        .headers
        .iter()
        .filter(|header| header.name == "x-native-result")
        .map(|header| header.value.as_slice())
        .collect();
    assert_eq!(headers, [b"one", b"two"]);

    session
        .auth()
        .unwrap()
        .authorize(vec![REQUEST_SCOPE.into()], AuthPrompt::Consent)
        .await
        .unwrap();
    let response = client
        .send(options(url("bearer"), Some(vec![REQUEST_SCOPE.into()])))
        .await
        .unwrap();
    assert_eq!(response.status_code, 409);
    assert_eq!(response.body, RESPONSE_BODY);
    let response = client.send(options(url("redirect"), None)).await.unwrap();
    assert_eq!(response.status_code, 307);
    assert!(response
        .headers
        .iter()
        .any(|header| header.name == "location" && header.value == b"/must-not-follow"));

    let denied = client
        .send(options(format!("https://127.0.0.1:{port}/anonymous"), None))
        .await
        .err()
        .unwrap();
    assert_eq!(denied.failure().code, 3416);
    let mut reserved = options(url("anonymous"), None);
    reserved.headers.push(TrustedRequestHeader {
        name: "authorization".into(),
        value: b"caller-supplied".to_vec(),
    });
    assert_eq!(
        client.send(reserved).await.err().unwrap().failure().code,
        1001
    );
    let mut malformed = options(url("anonymous"), None);
    malformed.headers.push(TrustedRequestHeader {
        name: "x-native-test".into(),
        value: vec![0],
    });
    assert_eq!(
        client.send(malformed).await.err().unwrap().failure().code,
        1001
    );
    let unapproved = client
        .send(options(
            url("anonymous"),
            Some(vec!["unapproved.read".into()]),
        ))
        .await
        .err()
        .unwrap();
    assert_eq!(unapproved.failure().code, 3412);
    developer.stop(false).await;
    let offline = client
        .send(options(url("anonymous"), None))
        .await
        .err()
        .unwrap();
    assert_eq!(offline.failure().code, 9001);
    sdk.unbind_app(stack.app_ref.clone(), true).await.unwrap();
    assert_eq!(
        client
            .send(options(url("anonymous"), None))
            .await
            .err()
            .unwrap()
            .failure()
            .code,
        9010
    );
    assert_eq!(calls.load(Ordering::SeqCst), 3);

    sdk.shutdown().await.unwrap();
    stack.stop().await;
}
