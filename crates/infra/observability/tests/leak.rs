//! L2 leak test (observability.md §3.2, CI gate G6): a synthetic sensitive corpus logged through every path must not
//! appear in the sink, and every line must follow the §2 schema.
mod common;

use mp_observability::types::{PersonRef, Secret, Sensitive};
use opentelemetry::trace::TracerProvider as _;

const CORPUS: [&str; 9] = [
    "13812345678",
    "alice.w@example.com",
    "11010519491231002X",
    "4111111111111111",
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_X",
    "abcdefghijklmnop1234",
    "sk-test1234567890abcdefXYZ",
    "SENTINEL-MESSAGE-BODY-7f3a",
    "acc_PERSON_123",
];

#[test]
fn should_not_leak_any_sample_through_any_logging_path() {
    let buf = common::Buf::default();
    let provider = opentelemetry_sdk::trace::SdkTracerProvider::builder().build();
    let sub = mp_observability::init::subscriber(
        common::info("ab-im"),
        buf.sink(),
        provider.tracer("leak"),
        "debug",
    );
    tracing::subscriber::with_default(sub, || {
        let span = tracing::info_span!(
            "im.send",
            op = "im.SendMessage",
            tenant_ref = "acc_PERSON_123",
            content_envelope = "SENTINEL-MESSAGE-BODY-7f3a"
        );
        let _g = span.enter();
        tracing::debug!(
            phase = "input",
            content_envelope = "SENTINEL-MESSAGE-BODY-7f3a",
            password = "sk-test1234567890abcdefXYZ",
            account_ref = "acc_PERSON_123",
            "send input"
        );
        tracing::info!(
            state = "13812345678",
            outcome = "ok",
            "accepted for alice.w@example.com"
        );
        tracing::warn!(
            unclassified_blob = "card 4111111111111111 id 11010519491231002X",
            error_code = "VALIDATION_FAILED",
            "bad input"
        );
        tracing::debug!(creds = ?Secret("Bearer abcdefghijklmnop1234"), body = ?Sensitive("SENTINEL-MESSAGE-BODY-7f3a"), who = ?PersonRef("acc_PERSON_123".into()), "wrapped");
        tracing::error!(
            token = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_X",
            "auth failed"
        );
    });
    let text = buf.text();
    assert!(!text.is_empty());
    for sample in CORPUS {
        assert!(!text.contains(sample), "leaked {sample}");
    }
    let lines = buf.lines();
    assert_eq!(lines.len(), 5);
    for l in &lines {
        for k in [
            "ts", "level", "service", "domain", "env", "region", "version", "trace_id", "span_id",
            "fields",
        ] {
            assert!(l.get(k).is_some(), "schema key {k} in {l}");
        }
        assert_eq!(l["service"], "ab-im");
        assert_eq!(l["op"], "im.SendMessage", "span field op is inherited");
        assert_eq!(l["trace_id"].as_str().map(str::len), Some(32));
        assert!(
            l.get("tenant_hash")
                .and_then(|v| v.as_str())
                .is_some_and(|h| h.len() == 16),
            "tenant_ref becomes tenant_hash"
        );
    }
    let first = &lines[0]["fields"];
    assert_eq!(first["password"], "[REDACTED]");
    assert_eq!(first["content_envelope"]["len"], 26);
    assert!(first.get("account_ref_hash").is_some() && first.get("account_ref").is_none());
    assert_eq!(lines[1]["fields"]["state"], "[PATTERN]");
    assert_eq!(lines[1]["outcome"], "ok");
    assert_eq!(lines[1]["message"], "accepted for [PATTERN]");
    assert!(
        lines[2]["fields"]["unclassified_blob"]["h"].is_string(),
        "unknown field is digested"
    );
    assert_eq!(lines[4]["fields"]["token"], "[REDACTED]");
}
