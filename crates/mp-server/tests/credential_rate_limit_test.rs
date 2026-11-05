//! f2 task 12.4: credential quotas use stable credential identities.

use actix_web::{dev::Service, test, web, App, HttpMessage, HttpResponse};
use mp_server::middleware::{
    credential_rate_limit_policy, CredentialKind, CredentialRateLimitRule, HttpRateLimitConfig,
    HttpRateLimiter, KeyStrategy, RateLimitCredential,
};

#[actix_web::test]
async fn should_return_1005_on_61st_request_from_same_manifest_token() {
    // given: the manifest-token policy is 60 rpm and each credential gets its own bucket
    let policy = credential_rate_limit_policy(CredentialRateLimitRule::ManifestToken);
    let app = test::init_service(
        App::new()
            .wrap(
                HttpRateLimiter::new(HttpRateLimitConfig {
                    window: policy.window,
                    max_requests: policy.max_requests,
                })
                .with_key_strategy(policy.key_strategy),
            )
            .wrap_fn(|req, srv| {
                let identifier = req
                    .headers()
                    .get("x-test-credential")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or("missing")
                    .to_owned();
                req.extensions_mut().insert(RateLimitCredential {
                    kind: CredentialKind::ManifestToken,
                    identifier,
                });
                srv.call(req)
            })
            .route(
                "/manifest",
                web::get().to(|| async { HttpResponse::Ok().finish() }),
            ),
    )
    .await;

    // when: one token reaches its 61st request
    for _ in 0..60 {
        let response = test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/manifest")
                .insert_header(("x-test-credential", "manifest-a"))
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), actix_web::http::StatusCode::OK);
    }
    let limited = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/manifest")
            .insert_header(("x-test-credential", "manifest-a"))
            .to_request(),
    )
    .await;

    // then: the same token gets 1005 while a different token keeps its own allowance
    assert_eq!(
        limited.status(),
        actix_web::http::StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(limited.headers().get("RateLimit-Limit").unwrap(), "60");
    assert_eq!(limited.headers().get("RateLimit-Remaining").unwrap(), "0");
    assert!(limited.headers().contains_key("Retry-After"));
    let body: serde_json::Value = test::read_body_json(limited).await;
    assert_eq!(body["code"], 1005);

    let other = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/manifest")
            .insert_header(("x-test-credential", "manifest-b"))
            .to_request(),
    )
    .await;
    assert_eq!(other.status(), actix_web::http::StatusCode::OK);
}

#[tokio::test]
async fn credential_rate_limit_defaults_cover_all_documented_route_rules() {
    // given / when
    let manifest = credential_rate_limit_policy(CredentialRateLimitRule::ManifestToken);
    let manifest_ip = credential_rate_limit_policy(CredentialRateLimitRule::ManifestIp);
    let host = credential_rate_limit_policy(CredentialRateLimitRule::Host);
    let search = credential_rate_limit_policy(CredentialRateLimitRule::SearchHost);
    let launch = credential_rate_limit_policy(CredentialRateLimitRule::LaunchCheckDevice);
    let oauth = credential_rate_limit_policy(CredentialRateLimitRule::OAuthTokenClient);

    // then
    assert!(matches!(
        manifest.key_strategy,
        KeyStrategy::Credential(CredentialKind::ManifestToken)
    ));
    assert_eq!(manifest.max_requests, 60);
    assert!(matches!(manifest_ip.key_strategy, KeyStrategy::Ip));
    assert_eq!(manifest_ip.max_requests, 1_200);
    assert!(matches!(
        host.key_strategy,
        KeyStrategy::Credential(CredentialKind::Host)
    ));
    assert_eq!(host.max_requests, 20_000);
    assert_eq!(search.max_requests, 3_000);
    assert!(matches!(
        search.key_strategy,
        KeyStrategy::Credential(CredentialKind::Host)
    ));
    assert!(matches!(
        launch.key_strategy,
        KeyStrategy::Credential(CredentialKind::Device)
    ));
    assert_eq!(launch.max_requests, 30);
    assert!(matches!(
        oauth.key_strategy,
        KeyStrategy::Credential(CredentialKind::OAuthClient)
    ));
    assert_eq!(oauth.max_requests, 300);
    assert!([manifest, manifest_ip, host, search, launch, oauth]
        .iter()
        .all(|policy| policy.window.as_secs() == 60));
}
