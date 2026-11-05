//! f2 task 13.1: required dependencies fail startup; Redis remains optional.

use mp_server::startup::{optional_dependency, required_dependency};

#[test]
fn should_fail_startup_when_audit_initialization_fails() {
    // given / when
    let result = required_dependency::<(), _>("audit", Err("audit backend unavailable"));

    // then
    let error = result.expect_err("audit is required before serving");
    assert!(error.to_string().contains("audit initialization failed"));
    assert!(!error.to_string().contains("audit backend unavailable"));
}

#[test]
fn should_fail_startup_when_storage_initialization_fails() {
    // given / when
    let result = required_dependency::<(), _>("storage", Err("object store unavailable"));

    // then
    let error = result.expect_err("storage is required before serving");
    assert!(error.to_string().contains("storage initialization failed"));
    assert!(!error.to_string().contains("object store unavailable"));
    assert_eq!(
        required_dependency("storage", Ok::<_, &str>(())).unwrap(),
        ()
    );
}

#[test]
fn should_continue_startup_when_redis_is_unavailable() {
    // given / when
    let redis = optional_dependency::<()>("redis", None);

    // then
    assert!(redis.is_none(), "Redis failure selects the local fallback");
    assert!(optional_dependency("redis", Some(())).is_some());
}
