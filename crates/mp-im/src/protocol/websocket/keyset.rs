//! Signed wire2 server key-set distribution (wire2-spec §4.3, ADR-0019 item 2).
//!
//! `GET /v2/wire/keyset` serves the key-set document signed by the **offline** Ed25519 wire root. SDKs pin the root
//! public key, fetch this document, verify the signature and pin the `active` key with the newest `not_before`
//! (`SignedKeySet::select_active`); they never trust an unsigned key or HS_REJECT content.
//!
//! Sources (first match wins):
//! * `MP_WIRE2_SIGNED_KEYSET` — the signed JSON document itself or a path to it (produced offline by the root
//!   holder for this node's keys). It is served verbatim after a consistency check (it must list this node's
//!   active key as `active`).
//! * `MP_WIRE2_DEV_KEYSET_ROOT_SEED` — **development only**: hex Ed25519 seed used to sign the node's current key
//!   set on the fly (logged as a warning; never set in production).
//!
//! Responses carry `Cache-Control: public, max-age=300` and a strong `ETag` (SHA-256 of the body); a matching
//! `If-None-Match` gets `304`. Without a configured source the endpoint answers `503 WIRE_KEYSET_UNAVAILABLE`.

use actix_web::{http::header, HttpRequest, HttpResponse};
use im_protocol::server::ServerKeyManager;
use im_protocol::wire2::keys::SignedKeySet;

/// Env var with the signed key-set JSON (or a path to it).
pub const SIGNED_KEYSET_ENV: &str = "MP_WIRE2_SIGNED_KEYSET";
/// Env var with a development-only Ed25519 root seed (hex, 32 bytes).
pub const DEV_ROOT_SEED_ENV: &str = "MP_WIRE2_DEV_KEYSET_ROOT_SEED";
/// Cache lifetime of the document (clients re-fetch on `HS_UNKNOWN_KEY_ID` regardless).
pub const KEYSET_MAX_AGE_SECS: u32 = 300;

/// A servable key-set document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeySetDocument {
    /// JSON body.
    pub body: Vec<u8>,
    /// Strong ETag (quoted hex SHA-256 of the body).
    pub etag: String,
}

impl KeySetDocument {
    /// Hashes the exact response bytes for HTTP revalidation.
    fn new(body: Vec<u8>) -> Self {
        use sha2::{Digest, Sha256};
        let etag = format!("\"{}\"", hex::encode(Sha256::digest(&body)));
        Self { body, etag }
    }
}

/// Why no document can be served.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySetUnavailable {
    /// No source configured.
    NotConfigured,
    /// The configured source is invalid (detail is operator-facing, never sent to clients).
    Invalid(String),
}

/// Resolve the document from the configured sources for `key_manager`'s current keys.
pub fn resolve_key_set_document(
    key_manager: &ServerKeyManager,
    signed: Option<&str>,
    dev_seed: Option<&str>,
) -> Result<KeySetDocument, KeySetUnavailable> {
    if let Some(raw) = signed.map(str::trim).filter(|v| !v.is_empty()) {
        let json = if raw.starts_with('{') {
            raw.to_string()
        } else {
            std::fs::read_to_string(raw)
                .map_err(|e| KeySetUnavailable::Invalid(format!("{SIGNED_KEYSET_ENV}: {e}")))?
        };
        let doc: SignedKeySet = serde_json::from_str(&json)
            .map_err(|e| KeySetUnavailable::Invalid(format!("{SIGNED_KEYSET_ENV}: {e}")))?;
        if let Some(active) = key_manager.pinned_key() {
            let listed = doc.keys.iter().any(|k| {
                k.key_id == hex::encode(active.key_id)
                    && k.state == im_protocol::wire2::KeyState::Active
            });
            if !listed {
                return Err(KeySetUnavailable::Invalid(
                    "signed key-set does not list this node's active key".into(),
                ));
            }
        }
        return Ok(KeySetDocument::new(
            serde_json::to_vec(&doc).expect("key-set serializes"),
        ));
    }
    if let Some(seed) = dev_seed.map(str::trim).filter(|v| !v.is_empty()) {
        let seed: [u8; 32] = hex::decode(seed)
            .ok()
            .and_then(|b| b.try_into().ok())
            .ok_or_else(|| {
                KeySetUnavailable::Invalid(format!("{DEV_ROOT_SEED_ENV} must be 32 hex bytes"))
            })?;
        let root = ed25519_dalek::SigningKey::from_bytes(&seed);
        tracing::warn!(
            root_public = %hex::encode(root.verifying_key().to_bytes()),
            "wire2 key-set signed with a DEVELOPMENT root seed ({DEV_ROOT_SEED_ENV}); never use in production"
        );
        let doc = key_manager.signed_key_set(1, &root);
        return Ok(KeySetDocument::new(
            serde_json::to_vec(&doc).expect("key-set serializes"),
        ));
    }
    Err(KeySetUnavailable::NotConfigured)
}

/// HTTP response for a resolved document and the request's `If-None-Match`.
pub fn key_set_response(
    req: &HttpRequest,
    document: &Result<KeySetDocument, KeySetUnavailable>,
) -> HttpResponse {
    match document {
        Ok(doc) => {
            let cache = format!("public, max-age={KEYSET_MAX_AGE_SECS}");
            let not_modified = req
                .headers()
                .get(header::IF_NONE_MATCH)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.split(',').any(|tag| tag.trim() == doc.etag));
            if not_modified {
                return HttpResponse::NotModified()
                    .insert_header((header::ETAG, doc.etag.clone()))
                    .insert_header((header::CACHE_CONTROL, cache))
                    .finish();
            }
            HttpResponse::Ok()
                .content_type("application/json")
                .insert_header((header::ETAG, doc.etag.clone()))
                .insert_header((header::CACHE_CONTROL, cache))
                .body(doc.body.clone())
        }
        Err(reason) => {
            if let KeySetUnavailable::Invalid(detail) = reason {
                tracing::error!("wire2 key-set unavailable: {detail}");
            }
            HttpResponse::ServiceUnavailable()
                .insert_header((header::CACHE_CONTROL, "no-store"))
                .json(serde_json::json!({"code": "WIRE_KEYSET_UNAVAILABLE"}))
        }
    }
}

/// Serves an explicit offline document or the standard configured key-set sources.
pub fn serve_current_key_set(
    request: &HttpRequest,
    keys: &ServerKeyManager,
    signed_override: Option<&str>,
) -> HttpResponse {
    let document = if let Some(source) = signed_override {
        resolve_key_set_document(keys, Some(source), None)
    } else {
        let signed = std::env::var(SIGNED_KEYSET_ENV).ok();
        let dev = std::env::var(DEV_ROOT_SEED_ENV).ok();
        resolve_key_set_document(keys, signed.as_deref(), dev.as_deref())
    };
    tracing::debug!(ok = document.is_ok(), "wire2 key-set requested");
    key_set_response(request, &document)
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::{body::to_bytes, test::TestRequest};
    use im_protocol::wire2::keys::{ServerKeySet, SignedKeySet};

    fn manager(seed: u8) -> ServerKeyManager {
        ServerKeyManager::new(ServerKeySet::single_active(
            [seed; 32],
            im_protocol::wire2::channel::now_us() - 1,
        ))
    }

    const ROOT_SEED: [u8; 32] = [0x2a; 32];

    #[test]
    fn dev_seed_signs_the_current_key_set_and_clients_verify_it() {
        let km = manager(3);
        let doc = resolve_key_set_document(&km, None, Some(&hex::encode(ROOT_SEED))).unwrap();
        let parsed: SignedKeySet = serde_json::from_slice(&doc.body).unwrap();
        let root = ed25519_dalek::SigningKey::from_bytes(&ROOT_SEED).verifying_key();
        let pinned = parsed
            .select_active(&root, im_protocol::wire2::channel::now_us())
            .unwrap();
        assert_eq!(Some(pinned), km.pinned_key());
        let other_root = ed25519_dalek::SigningKey::from_bytes(&[1; 32]).verifying_key();
        assert!(
            parsed
                .select_active(&other_root, im_protocol::wire2::channel::now_us())
                .is_err(),
            "only the pinned root verifies"
        );
    }

    #[test]
    fn offline_signed_document_is_served_verbatim_only_when_it_lists_this_node() {
        let km = manager(4);
        let root = ed25519_dalek::SigningKey::from_bytes(&ROOT_SEED);
        let json = serde_json::to_string(&km.signed_key_set(7, &root)).unwrap();
        let doc = resolve_key_set_document(&km, Some(&json), Some("ignored")).unwrap();
        assert_eq!(
            serde_json::from_slice::<SignedKeySet>(&doc.body)
                .unwrap()
                .version,
            7
        );
        let other = manager(5);
        assert!(matches!(
            resolve_key_set_document(&other, Some(&json), None),
            Err(KeySetUnavailable::Invalid(_))
        ));
        assert!(matches!(
            resolve_key_set_document(&km, Some("{not json"), None),
            Err(KeySetUnavailable::Invalid(_))
        ));
        assert!(matches!(
            resolve_key_set_document(&km, Some("/nonexistent/keyset.json"), None),
            Err(KeySetUnavailable::Invalid(_))
        ));
        assert_eq!(
            resolve_key_set_document(&km, None, None),
            Err(KeySetUnavailable::NotConfigured)
        );
        assert!(matches!(
            resolve_key_set_document(&km, None, Some("zz")),
            Err(KeySetUnavailable::Invalid(_))
        ));
    }

    #[tokio::test]
    async fn response_has_cache_headers_etag_and_conditional_304() {
        let doc = resolve_key_set_document(&manager(6), None, Some(&hex::encode(ROOT_SEED)));
        let req = TestRequest::get().uri("/v2/wire/keyset").to_http_request();
        let resp = key_set_response(&req, &doc);
        assert_eq!(resp.status(), 200);
        let etag = resp
            .headers()
            .get(header::ETAG)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=300"
        );
        assert!(etag.starts_with('"') && etag.len() == 66);
        let body = to_bytes(resp.into_body()).await.unwrap();
        assert_eq!(body.as_ref(), doc.as_ref().unwrap().body.as_slice());

        let req = TestRequest::get()
            .insert_header((header::IF_NONE_MATCH, etag.clone()))
            .to_http_request();
        assert_eq!(key_set_response(&req, &doc).status(), 304);
        let req = TestRequest::get()
            .insert_header((header::IF_NONE_MATCH, "\"other\""))
            .to_http_request();
        assert_eq!(key_set_response(&req, &doc).status(), 200);
    }

    #[tokio::test]
    async fn unconfigured_endpoint_fails_closed_with_503() {
        let req = TestRequest::get().to_http_request();
        let resp = key_set_response(&req, &Err(KeySetUnavailable::NotConfigured));
        assert_eq!(resp.status(), 503);
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        let body = to_bytes(resp.into_body()).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains("WIRE_KEYSET_UNAVAILABLE"));
    }
}
