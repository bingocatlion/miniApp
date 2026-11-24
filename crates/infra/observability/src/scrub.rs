//! Applies a log class to a value and runs the pattern layer over raw strings (observability.md §3.1).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::class::{class_of, LogClass};

static HITS: AtomicU64 = AtomicU64::new(0);

/// Pattern layer; `group` is the capture holding the sensitive part, `luhn` re-checks card candidates.
struct Pattern {
    re: Regex,
    group: usize,
    luhn: bool,
}

static PATTERNS: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    let p =
        |re: &str, group: usize, luhn: bool| Regex::new(re).map(|re| Pattern { re, group, luhn });
    [
        p(r"(?:MP_SENTINEL_|mpat_|mprt_|mpac_|mpmt_|mpdv_|hk_)[A-Za-z0-9_-]+", 0, false),
        p(r"eyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]*", 0, false),
        p(r"(?i)bearer\s+[A-Za-z0-9._~+/=-]{8,}", 0, false),
        p(r"(sk-[A-Za-z0-9_-]{16,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{30,})", 0, false),
        p(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}", 0, false),
        p(r"(?:^|[^0-9A-Za-z])([1-9][0-9]{5}(?:18|19|20)[0-9]{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12][0-9]|3[01])[0-9]{3}[0-9Xx])(?:[^0-9A-Za-z]|$)", 1, false),
        p(r"(?:^|[^0-9A-Za-z])(1[3-9][0-9]{9})(?:[^0-9A-Za-z]|$)", 1, false),
        p(r"(?:^|[^0-9A-Za-z])([0-9]{13,19})(?:[^0-9A-Za-z]|$)", 1, true),
    ]
    .into_iter()
    .flatten()
    .collect()
});

/// Placeholder for D values.
pub const REDACTED: &str = "[REDACTED]";
/// Placeholder for pattern hits inside raw strings.
pub const PATTERN: &str = "[PATTERN]";

static AUDIT_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?:mpat_|mprt_|mpdv_|mpcr_|mpmt_|mplt_|mphu_|mps_|whsec_|mpac_|hk_)[A-Za-z0-9_-]+",
        r"|eyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]*",
        r"|(?i:bearer\s+[A-Za-z0-9._~+/=-]{8,})",
    ))
    .expect("valid audit token pattern")
});

static PRIVATE_KEY_HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY(?: BLOCK)?-----")
        .expect("valid private key header pattern")
});

/// Redacts recognizable credential values while preserving surrounding audit text.
pub fn redact_audit_text(text: &mut String) {
    if let Some(masked) = masked_audit_text(text) {
        *text = masked;
    }
}

/// Returns a replacement only when the text contains recognizable credentials.
fn masked_audit_text(text: &str) -> Option<String> {
    if PRIVATE_KEY_HEADER.is_match(text) {
        return Some(REDACTED.into());
    }
    match AUDIT_TOKEN.replace_all(text, REDACTED) {
        std::borrow::Cow::Borrowed(_) => None,
        std::borrow::Cow::Owned(masked) => Some(masked),
    }
}

/// Normalizes audit field names to the naming used by the observability field catalog.
fn audit_field_name(name: &str) -> String {
    let mut normalized = String::with_capacity(name.len());
    let mut chars = name.chars().peekable();
    let mut previous = '\0';
    while let Some(ch) = chars.next() {
        if ch.is_ascii_uppercase()
            && (previous.is_ascii_lowercase()
                || previous.is_ascii_digit()
                || (previous.is_ascii_uppercase()
                    && chars.peek().is_some_and(char::is_ascii_lowercase)))
        {
            normalized.push('_');
        }
        normalized.push(if ch.is_ascii_alphanumeric() {
            ch.to_ascii_lowercase()
        } else {
            '_'
        });
        previous = ch;
    }
    normalized
}

/// Masks classified credential fields and recognized tokens in nested audit objects and arrays.
pub fn redact_audit_json(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            let mut renamed = Vec::new();
            for (name, value) in fields.iter_mut() {
                if class_of(&audit_field_name(name)) == LogClass::D {
                    *value = Value::String(REDACTED.into());
                } else {
                    redact_audit_json(value);
                }
                if let Some(masked) = masked_audit_text(name) {
                    renamed.push((name.clone(), masked));
                }
            }
            for (name, masked) in renamed {
                if let Some(value) = fields.remove(&name) {
                    // Keep the existing value if multiple keys map to the same redacted name.
                    fields.entry(masked).or_insert(value);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact_audit_json),
        Value::String(text) => redact_audit_text(text),
        _ => {}
    }
}

/// Number of pattern hits since start (metric `ab_obs_scrubber_pattern_hits_total`).
pub fn pattern_hits() -> u64 {
    HITS.load(Ordering::Relaxed)
}

/// Replaces every sensitive pattern in `s` with `[PATTERN]`; returns the cleaned text and the number of hits.
pub fn scan(s: &str) -> (String, u64) {
    let mut out = s.to_string();
    let mut hits = 0u64;
    for p in PATTERNS.iter() {
        loop {
            let found =
                p.re.captures_iter(&out)
                    .filter_map(|c| c.get(p.group))
                    .find(|m| !p.luhn || luhn(m.as_str()))
                    .map(|m| m.range());
            let Some(range) = found else { break };
            out.replace_range(range, PATTERN);
            hits += 1;
        }
    }
    if hits > 0 {
        HITS.fetch_add(hits, Ordering::Relaxed);
    }
    (out, hits)
}

/// HMAC-SHA256(key, value) first 16 hex (class B).
pub fn hmac16(key: &[u8], value: &str) -> String {
    use hmac::{Hmac, Mac};
    let Ok(mut mac) = <Hmac<Sha256> as Mac>::new_from_slice(key) else {
        return REDACTED.into();
    };
    mac.update(value.as_bytes());
    hex::encode(mac.finalize().into_bytes())[..16].to_string()
}

/// `{len, h}` digest (class C): h = SHA-256 first 8 hex.
pub fn digest(value: &str) -> Value {
    json!({"len": value.chars().count(), "h": hex::encode(Sha256::digest(value.as_bytes()))[..8].to_string()})
}

/// Scrubs one field: returns the (possibly renamed) key and the value to log.
pub fn scrub_field(name: &str, value: &Value, class: LogClass, key: &[u8]) -> (String, Value) {
    let text = || match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    match class {
        LogClass::A => match value {
            Value::String(s) => (name.to_string(), Value::String(scan(s).0)),
            other => (name.to_string(), other.clone()),
        },
        LogClass::B => (format!("{name}_hash"), Value::String(hmac16(key, &text()))),
        LogClass::C => (name.to_string(), digest(&text())),
        LogClass::D => (name.to_string(), Value::String(REDACTED.into())),
    }
}

/// Luhn checksum for bank-card candidates.
fn luhn(digits: &str) -> bool {
    let mut sum = 0u32;
    for (i, c) in digits.chars().rev().enumerate() {
        let Some(mut d) = c.to_digit(10) else {
            return false;
        };
        if i % 2 == 1 {
            d *= 2;
            if d > 9 {
                d -= 9;
            }
        }
        sum += d;
    }
    sum.is_multiple_of(10)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use serde_json::json;

    #[rstest]
    #[case("call 13812345678 now", "call [PATTERN] now")]
    #[case("mail alice.w@example.com please", "mail [PATTERN] please")]
    #[case("id 11010519491231002X ok", "id [PATTERN] ok")]
    #[case("card 4111111111111111 end", "card [PATTERN] end")]
    #[case("auth Bearer abcdefghijklmnop1234", "auth [PATTERN]")]
    #[case(
        "jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_X done",
        "jwt [PATTERN] done"
    )]
    #[case("key sk-test1234567890abcdefXYZ x", "key [PATTERN] x")]
    #[case("aws AKIAIOSFODNN7EXAMPLE x", "aws [PATTERN] x")]
    fn should_mask_each_sensitive_pattern(#[case] input: &str, #[case] want: &str) {
        let (out, hits) = scan(input);
        assert_eq!(out, want);
        assert_eq!(hits, 1);
    }

    #[rstest]
    #[case("order 4111111111111112 not luhn")]
    #[case("run_01m6crwh00f9vsrsazhp78er6a")]
    #[case("latency 1234567 ms")]
    #[case("im.SendMessage ok")]
    #[case("2026-10-29T05:00:00Z")]
    fn should_leave_harmless_strings_alone(#[case] input: &str) {
        assert_eq!(scan(input), (input.to_string(), 0));
    }

    #[test]
    fn should_apply_each_class() {
        let key = b"env-key";
        assert_eq!(
            scrub_field("state", &json!("active"), LogClass::A, key),
            ("state".to_string(), json!("active"))
        );
        assert_eq!(
            scrub_field("count", &json!(3), LogClass::A, key),
            ("count".to_string(), json!(3))
        );
        assert_eq!(
            scrub_field("note", &json!("13812345678"), LogClass::A, key),
            ("note".to_string(), json!(PATTERN))
        );
        let (k, v) = scrub_field("account_ref", &json!("acc_123"), LogClass::B, key);
        assert_eq!(
            (k.as_str(), v.as_str().map(str::len)),
            ("account_ref_hash", Some(16))
        );
        assert_eq!(v, json!(hmac16(key, "acc_123")));
        assert_ne!(
            hmac16(key, "acc_123"),
            hmac16(b"other-env", "acc_123"),
            "per-environment key"
        );
        assert_eq!(
            scrub_field("content", &json!("hello"), LogClass::C, key),
            ("content".to_string(), digest("hello"))
        );
        assert_eq!(digest("hello"), json!({"len": 5, "h": "2cf24dba"}));
        assert_eq!(
            scrub_field("password", &json!("p@ss"), LogClass::D, key),
            ("password".to_string(), json!(REDACTED))
        );
        assert_eq!(
            scrub_field("host_user_id", &json!(900001302), LogClass::B, key).0,
            "host_user_id_hash",
            "numbers are hashed too"
        );
    }

    #[test]
    fn should_count_pattern_hits() {
        let before = pattern_hits();
        scan("a 13812345678 b 13912345678");
        assert!(pattern_hits() >= before + 2);
    }

    #[test]
    fn should_check_luhn() {
        assert!(luhn("4111111111111111"));
        assert!(!luhn("4111111111111112"));
    }
}
