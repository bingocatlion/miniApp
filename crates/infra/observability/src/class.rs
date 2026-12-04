//! Log classes (observability.md §3) and the embedded catalog field table.

/// How a value may appear in logs, traces and metric labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogClass {
    /// Raw value allowed (still pattern-scanned when it is a string).
    A,
    /// HMAC-SHA256 with the per-environment key, first 16 hex; the field name gets `_hash`.
    B,
    /// Digest only `{len, h}` (h = SHA-256 first 8 hex). Default for unknown fields.
    C,
    /// Replaced by `[REDACTED]`.
    D,
}

/// Schema keys of observability.md §2 that are written as top-level attributes (class A, pattern-scanned).
pub const SCHEMA_KEYS: &[&str] = &[
    "op",
    "outcome",
    "error_code",
    "latency_ms",
    "principal_kind",
    "request_id",
    "event_id",
    "phase",
    "domain",
    "message",
    "role",
    "module",
    "surface",
    "app_id",
];

/// Class of a field name: the embedded catalog table, schema keys as A, everything else C.
pub fn class_of(name: &str) -> LogClass {
    if matches!(
        name.to_ascii_lowercase().as_str(),
        "sign"
            | "sign_key"
            | "sign_key_enc"
            | "x-host-sign"
            | "x_host_sign"
            | "totp"
            | "code"
            | "mt"
            | "s"
    ) {
        return LogClass::D;
    }
    if SCHEMA_KEYS.contains(&name) {
        return LogClass::A;
    }
    if let Some(c) = TABLE.get(name) {
        return *c;
    }
    // Unknown field: secret-looking names are redacted (same rule as scripts/dd/gen-log-fields.mjs), the rest digested.
    if SECRET_NAME.is_match(name) && !NOT_SECRET_NAME.is_match(name) {
        return LogClass::D;
    }
    LogClass::C
}

static SECRET_NAME: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(^|_)(password|passwd|passphrase|secret|refresh|api_key|private_key|signature|usersig|jwt|otp|code_verifier|virtual_key|credential|cvv|card_number|pan)$|(^|_)token$|^(access|refresh|id|bearer|session|page|resume|upload|download|ticket|data)_token|_secret$|^secret$|^sig$|^(creds|authorization|cookie|api_key)$")
        .unwrap_or_else(|_| regex::Regex::new("$^").unwrap_or_else(|_| unreachable!("constant regex")))
});
static NOT_SECRET_NAME: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(_ref|_refs|_hash|_count|_at|_id|_kind|_type|_state|_mode|_seconds)$")
        .unwrap_or_else(|_| unreachable!("constant regex"))
});

/// `contracts/log-fields.json`, embedded at compile time.
static TABLE: std::sync::LazyLock<std::collections::HashMap<String, LogClass>> =
    std::sync::LazyLock::new(|| {
        let raw: serde_json::Value =
            serde_json::from_str(include_str!("../../../../docs/contracts/log-fields.json"))
                .unwrap_or_default();
        raw["fields"]
            .as_object()
            .map(|m| {
                m.iter()
                    .map(|(k, v)| {
                        let class = match v["class"].as_str() {
                            Some("A") => LogClass::A,
                            Some("B") => LogClass::B,
                            Some("D") => LogClass::D,
                            _ => LogClass::C,
                        };
                        (k.clone(), class)
                    })
                    .collect()
            })
            .unwrap_or_default()
    });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_use_the_catalog_table_and_default_unknown_fields_to_digest() {
        assert_eq!(class_of("password"), LogClass::D);
        assert_eq!(class_of("refresh_token"), LogClass::D);
        assert_eq!(class_of("user_ref"), LogClass::B);
        assert_eq!(class_of("tenant_ref"), LogClass::B);
        assert_eq!(class_of("content_envelope"), LogClass::C);
        assert_eq!(class_of("version_ref"), LogClass::A);
        assert_eq!(class_of("state"), LogClass::A);
        assert_eq!(class_of("op"), LogClass::A, "schema key");
        assert_eq!(
            class_of("message"),
            LogClass::A,
            "event message is pattern-scanned, not digested"
        );
        assert_eq!(
            class_of("some_field_nobody_classified"),
            LogClass::C,
            "fail-safe default"
        );
        assert_eq!(
            class_of("token"),
            LogClass::D,
            "unknown but secret-looking names are redacted"
        );
        assert_eq!(class_of("authorization"), LogClass::D);
        assert_eq!(
            class_of("token_count"),
            LogClass::C,
            "counts are not secrets (unknown field -> digest)"
        );
    }
}
