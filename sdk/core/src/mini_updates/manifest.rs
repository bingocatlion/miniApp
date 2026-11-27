//! Manifest URL and manifest token (mp-sdk-core.md §2 `updates/manifest.rs`, R26).
//!
//! The SDK does not fetch the manifest; dimina fetches it from the URL assembled here, which
//! carries only the `mt=<mpmt_>` token (no per-request signature).

use serde::{Deserialize, Serialize};

/// `mpmt_` rotation starts this many milliseconds before expiry (7 days, §8).
pub const MANIFEST_TOKEN_ROTATE_BEFORE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// A manifest token (`mpmt_`, returned by `dist.device.register`, valid 30 days).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestToken {
    /// The `mpmt_` token value.
    pub token: String,
    /// Expiry in Unix milliseconds.
    pub expires_at_ms: i64,
}

impl ManifestToken {
    /// True when `dist.manifest_token.rotate` is due at `now_ms` (7 days before expiry).
    pub fn needs_rotation(&self, now_ms: i64) -> bool {
        now_ms
            >= self
                .expires_at_ms
                .saturating_sub(MANIFEST_TOKEN_ROTATE_BEFORE_MS)
    }
}

/// Builds `{manifest_endpoint}?mt={token}&lang={lang}` with query values percent-encoded.
pub fn manifest_url(manifest_endpoint: &str, token: &ManifestToken, lang: &str) -> String {
    manifest_url_with_token(manifest_endpoint, &token.token, lang)
}

/// Assemble a URL while borrowing the enrolled device's opaque token.
pub(crate) fn manifest_url_with_token(manifest_endpoint: &str, token: &str, lang: &str) -> String {
    let mut url = String::with_capacity(manifest_endpoint.len() + token.len() + 16);
    url.push_str(manifest_endpoint);
    url.push(if manifest_endpoint.contains('?') {
        '&'
    } else {
        '?'
    });
    url.push_str("mt=");
    url.extend(url::form_urlencoded::byte_serialize(token.as_bytes()));
    url.push_str("&lang=");
    url.extend(url::form_urlencoded::byte_serialize(lang.as_bytes()));
    tracing::debug!(endpoint = manifest_endpoint, lang, "manifest_url");
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(expires_at_ms: i64) -> ManifestToken {
        ManifestToken {
            token: "mpmt_abc".to_string(),
            expires_at_ms,
        }
    }

    #[test]
    fn should_append_token_and_lang_to_manifest_endpoint() {
        let url = manifest_url("https://cdn.example/a/manifest", &token(0), "zh-CN");
        assert_eq!(url, "https://cdn.example/a/manifest?mt=mpmt_abc&lang=zh-CN");
    }

    #[test]
    fn should_use_ampersand_and_encode_when_endpoint_has_query() {
        let mut t = token(0);
        t.token = "mpmt_a+b".to_string();
        let url = manifest_url("https://cdn.example/m?v=1", &t, "en US");
        assert_eq!(url, "https://cdn.example/m?v=1&mt=mpmt_a%2Bb&lang=en+US");
    }

    #[test]
    fn should_need_rotation_only_inside_last_seven_days() {
        let expires = 100 * MANIFEST_TOKEN_ROTATE_BEFORE_MS;
        let t = token(expires);
        assert!(!t.needs_rotation(expires - MANIFEST_TOKEN_ROTATE_BEFORE_MS - 1));
        assert!(t.needs_rotation(expires - MANIFEST_TOKEN_ROTATE_BEFORE_MS));
        assert!(t.needs_rotation(expires + 1));
    }
}
