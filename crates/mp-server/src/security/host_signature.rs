//! Canonical request signing for distribution hosts.

use hmac::{Hmac, Mac};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use sha2::{Digest, Sha256};

/// RFC 3986 permits letters, digits and these four punctuation marks unescaped.
const QUERY_ESCAPE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Inputs captured from a host-signed HTTP request.
#[derive(Clone, Copy)]
pub struct HostSignatureRequest<'a> {
    /// HTTP method as received.
    pub method: &'a str,
    /// Escaped path as received, without the query.
    pub path: &'a str,
    /// Raw query without the leading question mark.
    pub query: &'a str,
    /// Timestamp text sent by the caller.
    pub timestamp: &'a str,
    /// Raw body bytes. GET always signs an empty body.
    pub body: &'a [u8],
}

/// A request cannot be represented by the host signature format.
#[derive(Debug, thiserror::Error)]
#[error("invalid host signature input")]
pub struct InvalidHostSignatureInput;

/// Sign a distribution request using the derived host key.
///
/// ```
/// use mp_server::security::host_signature::{sign, verify, HostSignatureRequest};
///
/// let key = [0x42; 32];
/// let request = HostSignatureRequest {
///     method: "GET",
///     path: "/v1/dist/search",
///     query: "q=example&ts=1795587000&host=hk_example",
///     timestamp: "1795587000",
///     body: b"",
/// };
/// let signature = sign(&key, &request)?;
/// assert!(verify(&key, &request, &signature)?);
/// # Ok::<(), mp_server::security::host_signature::InvalidHostSignatureInput>(())
/// ```
pub fn sign(
    key: &[u8; 32],
    request: &HostSignatureRequest<'_>,
) -> Result<String, InvalidHostSignatureInput> {
    let signature = hex::encode(request_mac(key, request)?.finalize().into_bytes());
    tracing::debug!(
        query_bytes = request.query.len(),
        request_body_bytes = request.body.len(),
        "host signature computed"
    );
    Ok(signature)
}

/// Verify a lowercase HMAC-SHA256 tag using the MAC library's constant-time check.
pub fn verify(
    key: &[u8; 32],
    request: &HostSignatureRequest<'_>,
    signature: &str,
) -> Result<bool, InvalidHostSignatureInput> {
    // A single text spelling also provides a stable identity for the replay cache.
    if signature.len() != 64
        || !signature
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Ok(false);
    }
    let mut supplied = [0; 32];
    hex::decode_to_slice(signature, &mut supplied).map_err(|_| InvalidHostSignatureInput)?;
    let matched = request_mac(key, request)?.verify_slice(&supplied).is_ok();
    tracing::debug!(
        query_bytes = request.query.len(),
        request_body_bytes = request.body.len(),
        matched,
        "host signature checked"
    );
    Ok(matched)
}

/// Build the MAC without logging the key or request content.
fn request_mac(
    key: &[u8; 32],
    request: &HostSignatureRequest<'_>,
) -> Result<Hmac<Sha256>, InvalidHostSignatureInput> {
    let canonical = canonical_request(request)?;
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts a 32-byte key");
    mac.update(canonical.as_bytes());
    Ok(mac)
}

/// Preserve path and timestamp text and bind the digest of the original request body.
fn canonical_request(
    request: &HostSignatureRequest<'_>,
) -> Result<String, InvalidHostSignatureInput> {
    if [request.method, request.path, request.timestamp]
        .iter()
        .any(|field| field.bytes().any(|byte| byte.is_ascii_control()))
    {
        return Err(InvalidHostSignatureInput);
    }
    let query = canonical_query(request.query)?;
    let body = if request.method == "GET" {
        &[]
    } else {
        request.body
    };
    Ok(format!(
        "{}\n{}\n{query}\n{}\n{}",
        request.method,
        request.path,
        request.timestamp,
        hex::encode(Sha256::digest(body)),
    ))
}

/// Sort decoded keys by their UTF-8 bytes, preserving the order of repeated values.
fn canonical_query(raw: &str) -> Result<String, InvalidHostSignatureInput> {
    let mut pairs = Vec::new();
    for field in raw.split('&').filter(|field| !field.is_empty()) {
        let (key, value) = field.split_once('=').unwrap_or((field, ""));
        let key = decode_query_component(key)?;
        if key != "sign" {
            pairs.push((key, decode_query_component(value)?));
        }
    }
    pairs.sort_by(|(left, _), (right, _)| left.cmp(right));
    Ok(pairs
        .into_iter()
        .map(|(key, value)| {
            format!(
                "{}={}",
                utf8_percent_encode(&key, QUERY_ESCAPE),
                utf8_percent_encode(&value, QUERY_ESCAPE)
            )
        })
        .collect::<Vec<_>>()
        .join("&"))
}

/// Decode form query syntax without repairing malformed escapes or invalid UTF-8.
pub(crate) fn decode_query_component(raw: &str) -> Result<String, InvalidHostSignatureInput> {
    let mut input = raw.bytes();
    let mut decoded = Vec::with_capacity(raw.len());
    while let Some(byte) = input.next() {
        decoded.push(match byte {
            b'+' => b' ',
            b'%' => {
                let hex = [
                    input.next().ok_or(InvalidHostSignatureInput)?,
                    input.next().ok_or(InvalidHostSignatureInput)?,
                ];
                let mut value = [0];
                hex::decode_to_slice(hex, &mut value).map_err(|_| InvalidHostSignatureInput)?;
                value[0]
            }
            _ => byte,
        });
    }
    String::from_utf8(decoded).map_err(|_| InvalidHostSignatureInput)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Vector {
        name: String,
        key_bytes: [u8; 32],
        method: String,
        path: String,
        query: String,
        timestamp: String,
        body: String,
        canonical: String,
        signature: String,
    }

    impl Vector {
        /// Borrow the exact wire input represented by the reference vector.
        fn request(&self) -> HostSignatureRequest<'_> {
            HostSignatureRequest {
                method: &self.method,
                path: &self.path,
                query: &self.query,
                timestamp: &self.timestamp,
                body: self.body.as_bytes(),
            }
        }
    }

    /// Read shared vectors independently checked by the OpenSSL script.
    fn vectors() -> Vec<Vector> {
        serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/contracts/fixtures/host-sign-vectors.json"
        )))
        .unwrap()
    }

    /// GET uses an empty body and a sorted, encoded query with the signature removed.
    #[test]
    fn should_sign_the_get_query_vector() {
        let fixtures = vectors();
        let vector = &fixtures[0];
        assert_eq!(vector.name, "get_query");
        assert_eq!(
            canonical_request(&vector.request()).unwrap(),
            vector.canonical
        );
        assert_eq!(
            sign(&vector.key_bytes, &vector.request()).unwrap(),
            vector.signature
        );
    }

    /// Verification binds the POST bytes before any JSON parsing or rewriting.
    #[test]
    fn should_reject_post_body_changes() {
        let fixtures = vectors();
        let vector = &fixtures[1];
        assert_eq!(vector.name, "post_headers");
        let request = vector.request();
        assert!(verify(&vector.key_bytes, &request, &vector.signature).unwrap());
        let changed = HostSignatureRequest {
            body: b"{\"events\": []}",
            ..request
        };
        assert!(!verify(&vector.key_bytes, &changed, &vector.signature).unwrap());
    }

    /// Rust and OpenSSL must agree on both POST vectors, including an escaped path.
    #[test]
    fn should_match_the_post_header_and_empty_body_vectors() {
        for vector in &vectors()[1..] {
            let request = vector.request();
            assert_eq!(
                canonical_request(&request).unwrap(),
                vector.canonical,
                "{}",
                vector.name
            );
            assert_eq!(
                sign(&vector.key_bytes, &request).unwrap(),
                vector.signature,
                "{}",
                vector.name
            );
            assert!(
                verify(&vector.key_bytes, &request, &vector.signature).unwrap(),
                "{}",
                vector.name
            );
        }
    }

    /// Decoding precedes sorting and re-encoding, with stable ordering for repeated keys.
    #[test]
    fn should_preserve_distinct_query_values_and_sort_decoded_keys() {
        let query = "é=first&z=%2b&%C3%A9=second&b=+&a=%20&%73ign=ignored";
        assert_eq!(
            canonical_query(query).unwrap(),
            "a=%20&b=%20&z=%2B&%C3%A9=first&%C3%A9=second"
        );
        assert_eq!(
            canonical_query("flag&&empty=&x=-._~").unwrap(),
            "empty=&flag=&x=-._~"
        );
        assert_eq!(canonical_query("a=x%26b%3Dy").unwrap(), "a=x%26b%3Dy");
        assert_ne!(
            canonical_query("a=x%26b%3Dy").unwrap(),
            canonical_query("a=x&b=y").unwrap()
        );
    }

    /// A malformed request cannot enter the same signature domain as repaired text.
    #[test]
    fn should_reject_malformed_query_and_control_characters_in_signed_fields() {
        let fixtures = vectors();
        let vector = &fixtures[1];
        let request = vector.request();
        for query in ["q=%", "q=%A", "q=%g0", "%ff=value", "q=%C3%28"] {
            let malformed = HostSignatureRequest { query, ..request };
            assert!(sign(&vector.key_bytes, &malformed).is_err(), "{query}");
            assert!(
                verify(&vector.key_bytes, &malformed, &vector.signature).is_err(),
                "{query}"
            );
        }
        for malformed in [
            HostSignatureRequest {
                method: "PO\nST",
                ..request
            },
            HostSignatureRequest {
                path: "/a\r/b",
                ..request
            },
            HostSignatureRequest {
                timestamp: "1795587100\n",
                ..request
            },
        ] {
            assert!(sign(&vector.key_bytes, &malformed).is_err());
        }
    }

    /// Reject tampering and alternate encodings of a MAC accepted by the replay cache.
    #[test]
    fn should_reject_changed_request_fields_keys_and_signature_text() {
        let fixtures = vectors();
        let vector = &fixtures[2];
        let request = vector.request();
        for changed in [
            HostSignatureRequest {
                method: "GET",
                ..request
            },
            HostSignatureRequest {
                path: "/v1/dist/test%2fpath",
                ..request
            },
            HostSignatureRequest {
                query: "q=new",
                ..request
            },
            HostSignatureRequest {
                timestamp: "1795587201",
                ..request
            },
        ] {
            assert!(!verify(&vector.key_bytes, &changed, &vector.signature).unwrap());
        }
        assert!(!verify(&[0; 32], &request, &vector.signature).unwrap());
        for rejected in [
            vector.signature.to_ascii_uppercase(),
            "g".repeat(64),
            vector.signature[..63].to_owned(),
        ] {
            assert!(!verify(&vector.key_bytes, &request, &rejected).unwrap());
        }
    }
}
