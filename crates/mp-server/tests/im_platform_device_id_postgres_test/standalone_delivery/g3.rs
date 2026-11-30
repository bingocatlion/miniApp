//! Local production-process contract for the staging G3 operator check.

use super::{
    load::{execute_probe, probe_diagnostic, ProbeFixture},
    APP_ID, APP_REF,
};
use serde_json::{json, Value};

/// Requires the declared WSS endpoint and then verifies the normal send and history receipt.
#[actix_web::test]
#[ignore = "requires disposable PostgreSQL/Redis and MP_TEST_STANDALONE_GATEWAY_BIN"]
async fn should_verify_g3_against_the_declared_standalone_endpoint() {
    let fixture = ProbeFixture::start(2, false).await;
    let input = |endpoint: &str| {
        json!({
            "authOrigin": fixture.auth.origin,
            "wireAppRef": APP_REF,
            "expectedEndpoint": endpoint,
            "sender": fixture.devices[0],
            "recipient": fixture.devices[1],
        })
    };

    let output = execute_probe(
        fixture.directory.path(),
        "g3-im.sh",
        input("wss://127.0.0.1:1/ws/integrated"),
    )
    .await;
    assert!(!output.status.success() && output.stdout.is_empty());
    let diagnostic = probe_diagnostic(&output.stderr);
    assert!(
        diagnostic.contains("sender credentials or handshake failed (InvalidInput "),
        "G3 must refuse the different credential endpoint before delivery: {diagnostic}"
    );
    assert!(!String::from_utf8_lossy(&output.stderr).contains("wire2 channel established"));

    let output = execute_probe(
        fixture.directory.path(),
        "g3-im.sh",
        input(&fixture.endpoint),
    )
    .await;
    assert!(
        output.status.success(),
        "matching endpoint must pass G3: {}",
        probe_diagnostic(&output.stderr)
    );
    let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(receipt["gate"], "g3-im");
    assert_eq!(receipt["verifiedEndpoint"], fixture.endpoint);
    assert_eq!(receipt["appId"], APP_ID);
    assert_eq!(receipt["wireMajor"], 2);
    assert!(receipt["convSeq"].as_i64().unwrap() > 0);
    fixture.stop().await;
    println!("STANDALONE_G3_RECEIPT {receipt}");
}
