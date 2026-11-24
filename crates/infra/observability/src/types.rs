//! Wrappers that keep sensitive values out of `Debug`/`Display` (observability.md §3.1 type layer).

use std::fmt;

/// Class D value (credential, token, key): prints `[REDACTED]`.
#[derive(Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(transparent)]
pub struct Secret<T>(pub T);

impl<T> From<T> for Secret<T> {
    fn from(value: T) -> Self {
        Self(value)
    }
}

impl<T> Secret<T> {
    /// Accesses the original credential at the point where it is needed.
    pub fn expose(&self) -> &T {
        &self.0
    }
}

/// Class C value (message text, prompt, payload): prints `{len,h}` of its `Display` form.
#[derive(Clone, PartialEq, Eq)]
pub struct Sensitive<T>(pub T);

/// Class B value (a person/tenant identifier): prints `hash:<16 hex>` with the process key set by [`set_person_key`].
#[derive(Clone, PartialEq, Eq)]
pub struct PersonRef(pub String);

/// Sets the per-environment HMAC key used by [`PersonRef`] formatting (done by [`crate::init::init`]).
pub fn set_person_key(key: &[u8]) {
    if let Ok(mut k) = PERSON_KEY.write() {
        *k = key.to_vec();
    }
}

static PERSON_KEY: std::sync::RwLock<Vec<u8>> = std::sync::RwLock::new(Vec::new());

impl<T> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(crate::scrub::REDACTED)
    }
}
impl<T> fmt::Display for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(crate::scrub::REDACTED)
    }
}
impl<T: fmt::Display> fmt::Debug for Sensitive<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = self.0.to_string();
        let d = crate::scrub::digest(&text);
        write!(
            f,
            r#"{{"len":{},"h":"{}"}}"#,
            d["len"],
            d["h"].as_str().unwrap_or_default()
        )
    }
}
impl<T: fmt::Display> fmt::Display for Sensitive<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}
impl fmt::Debug for PersonRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let key = PERSON_KEY.read().map(|k| k.clone()).unwrap_or_default();
        write!(f, "hash:{}", crate::scrub::hmac16(&key, &self.0))
    }
}
impl fmt::Display for PersonRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_never_print_wrapped_values() {
        let s = Secret("sk-live-abcdef");
        assert_eq!(format!("{s:?} {s}"), "[REDACTED] [REDACTED]");
        let c = Sensitive("hello");
        assert_eq!(format!("{c:?}"), r#"{"len":5,"h":"2cf24dba"}"#);
        assert_eq!(format!("{c}"), r#"{"len":5,"h":"2cf24dba"}"#);
        set_person_key(b"env-key");
        let p = PersonRef("acc_123".into());
        let shown = format!("{p:?}");
        assert!(shown.starts_with("hash:") && shown.len() == 21, "{shown}");
        assert!(!shown.contains("acc_123"));
        assert_eq!(format!("{p}"), shown);
    }
}
