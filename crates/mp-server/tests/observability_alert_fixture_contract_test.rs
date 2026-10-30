use std::fs;

#[test]
fn auth_session_outbox_fixture_is_owned_by_its_dedicated_fixture() {
    let policy_fixture = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/config/prometheus/authorization_policy_event_rules_test.yml"
    ))
    .expect("read policy-event alert fixture");
    let auth_fixture = fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/config/prometheus/auth_session_outbox_rules_test.yml"
    ))
    .expect("read auth-session alert fixture");

    assert!(
        auth_fixture.contains("AuthSessionOutboxFailures")
            && auth_fixture.contains("AuthSessionOutboxDeliveryStalled"),
        "dedicated fixture must own auth-session alert cases"
    );
    assert!(
        !policy_fixture.contains("AuthSessionOutboxFailures")
            && !policy_fixture.contains("AuthSessionOutboxDeliveryStalled")
            && !policy_fixture.contains("auth_session_outbox_failures_total")
            && !policy_fixture.contains("auth_session_outbox_delivered_total"),
        "policy-event fixture must not duplicate auth-session alert cases"
    );
}
