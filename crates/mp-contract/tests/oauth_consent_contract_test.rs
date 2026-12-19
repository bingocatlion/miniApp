use mp_contract::OauthAuthorizeConsentResponse;
use serde_json::json;

/// Verifies that the wire DTO preserves both consent outcomes and omits absent fields.
#[test]
fn should_round_trip_approved_and_denied_consent() {
    let results = [
        json!({"status": "denied"}),
        json!({
            "status": "code",
            "code": "fixture-authorization-code",
            "expires_in": 60,
            "granted_scopes": ["openid", "profile"]
        }),
    ];

    for expected in results {
        let response: OauthAuthorizeConsentResponse = serde_json::from_value(expected.clone())
            .expect("each consent outcome must deserialize");
        assert_eq!(
            serde_json::to_value(response).expect("consent response must serialize"),
            expected
        );
    }
}
