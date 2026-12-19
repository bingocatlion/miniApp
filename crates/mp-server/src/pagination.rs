//! Pagination extractors (`api-conventions.md` §3, `http-surface` spec「控制台分页参数」「游标分页」).
//!
//! - Console surfaces: [`PageParams`] — `page` ≥ 1, `page_size` 1–200, `sort=field:asc|desc` from a
//!   per-endpoint whitelist; violations return 1001 with `details.fields[]`.
//! - Dist / open API: [`CursorParams`] — opaque base64url `cursor` signed with HMAC-SHA256 and
//!   carrying `(sort_key, id)` plus its issue time; `limit` 1–100. Expired (> 24 h) or tampered
//!   cursors return 1004.

use crate::errors::{ErrorCode, JsonApiError};
use actix_web::{dev::Payload, web, FromRequest, HttpRequest};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::HashMap;
use std::future::{ready, Ready};
use std::marker::PhantomData;

/// Default `page_size` for console lists.
pub const DEFAULT_PAGE_SIZE: u32 = 20;
/// Largest `page_size` for console lists.
pub const MAX_PAGE_SIZE: u32 = 200;
/// Default `limit` for cursor lists.
pub const DEFAULT_LIMIT: u32 = 20;
/// Largest `limit` for cursor lists.
pub const MAX_LIMIT: u32 = 100;
/// Cursor lifetime in seconds (24 h).
pub const CURSOR_TTL_SECS: i64 = 24 * 3600;

/// Sort direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDir {
    Asc,
    Desc,
}

/// One sort key; lists always add `id` in the same direction as tie-breaker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SortSpec {
    pub field: &'static str,
    pub dir: SortDir,
}

/// Per-endpoint sort whitelist. `FIELDS` must include `created_at` for the default sort.
pub trait SortWhitelist {
    const FIELDS: &'static [&'static str];
}

/// Whitelist for lists sortable only by creation time.
pub struct CreatedAtOnly;

impl SortWhitelist for CreatedAtOnly {
    const FIELDS: &'static [&'static str] = &["created_at"];
}

/// Validated console page parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageParams<W: SortWhitelist = CreatedAtOnly> {
    pub page: u32,
    pub page_size: u32,
    /// Defaults to `created_at DESC` (then `id DESC`).
    pub sort: SortSpec,
    _whitelist: PhantomData<W>,
}

impl<W: SortWhitelist> PageParams<W> {
    /// Row offset of the page.
    pub fn offset(&self) -> u64 {
        u64::from(self.page - 1) * u64::from(self.page_size)
    }

    /// Validates raw query parameters; every bad field is reported at once.
    pub fn parse(query: &HashMap<String, String>) -> Result<Self, JsonApiError> {
        let mut bad: Vec<(&str, &str)> = Vec::new();
        let page = match query.get("page") {
            None => 1,
            Some(v) => match v.parse::<u32>() {
                Ok(p) if p >= 1 => p,
                _ => {
                    bad.push(("page", "out_of_range"));
                    1
                }
            },
        };
        let page_size = match query.get("page_size") {
            None => DEFAULT_PAGE_SIZE,
            Some(v) => match v.parse::<u32>() {
                Ok(n) if (1..=MAX_PAGE_SIZE).contains(&n) => n,
                _ => {
                    bad.push(("page_size", "out_of_range"));
                    DEFAULT_PAGE_SIZE
                }
            },
        };
        let sort = match query.get("sort") {
            None => Some(SortSpec {
                field: "created_at",
                dir: SortDir::Desc,
            }),
            Some(v) => parse_sort(v, W::FIELDS),
        };
        let sort = match sort {
            Some(s) => s,
            None => {
                bad.push(("sort", "not_allowed"));
                SortSpec {
                    field: "created_at",
                    dir: SortDir::Desc,
                }
            }
        };
        if !bad.is_empty() {
            tracing::debug!(?bad, "page params rejected");
            return Err(JsonApiError::invalid_fields(&bad));
        }
        Ok(Self {
            page,
            page_size,
            sort,
            _whitelist: PhantomData,
        })
    }
}

/// Parses `field:asc|desc` (direction defaults to desc) against `fields`.
fn parse_sort(raw: &str, fields: &'static [&'static str]) -> Option<SortSpec> {
    let (name, dir) = match raw.split_once(':') {
        Some((n, "asc")) => (n, SortDir::Asc),
        Some((n, "desc")) => (n, SortDir::Desc),
        Some(_) => return None,
        None => (raw, SortDir::Desc),
    };
    let field = fields.iter().copied().find(|f| *f == name)?;
    Some(SortSpec { field, dir })
}

fn query_map(req: &HttpRequest) -> HashMap<String, String> {
    web::Query::<HashMap<String, String>>::from_query(req.query_string())
        .map(|q| q.into_inner())
        .unwrap_or_default()
}

impl<W: SortWhitelist> FromRequest for PageParams<W> {
    type Error = JsonApiError;
    type Future = Ready<Result<Self, Self::Error>>;

    fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
        ready(Self::parse(&query_map(req)))
    }
}

/// Position carried by a cursor: the last row's sort key and id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CursorPosition {
    pub sort_key: String,
    pub id: String,
}

#[derive(Serialize, Deserialize)]
struct CursorPayload {
    k: String,
    id: String,
    /// Issue time, unix seconds.
    iat: i64,
}

/// Signs and verifies cursors. Register it as `web::Data<CursorCodec>`.
#[derive(Clone)]
pub struct CursorCodec {
    key: Vec<u8>,
}

impl std::fmt::Debug for CursorCodec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CursorCodec { key: <redacted> }")
    }
}

type HmacSha256 = Hmac<Sha256>;

impl CursorCodec {
    /// Codec whose key is derived from the server secret, so cursor keys never equal JWT keys.
    pub fn from_server_secret(secret: &[u8]) -> Self {
        let mut mac = HmacSha256::new_from_slice(secret).expect("hmac accepts any key length");
        mac.update(b"mp-cursor-v1");
        Self {
            key: mac.finalize().into_bytes().to_vec(),
        }
    }

    fn mac(&self, data: &[u8]) -> HmacSha256 {
        let mut mac = HmacSha256::new_from_slice(&self.key).expect("hmac accepts any key length");
        mac.update(data);
        mac
    }

    /// Derives an independent cursor signer for an endpoint, principal and query view.
    #[cfg(any(feature = "miniapp-sdk-oauth", feature = "miniapp-distribution"))]
    pub(crate) fn scoped(&self, parts: &[&[u8]]) -> Self {
        let mut mac = self.mac(b"mp-cursor-scope-v1");
        for part in parts {
            mac.update(&(part.len() as u64).to_be_bytes());
            mac.update(part);
        }
        Self {
            key: mac.finalize().into_bytes().to_vec(),
        }
    }

    /// Encodes `pos` issued at `now` (unix seconds).
    pub fn encode(&self, pos: &CursorPosition, now: i64) -> String {
        let payload = serde_json::to_vec(&CursorPayload {
            k: pos.sort_key.clone(),
            id: pos.id.clone(),
            iat: now,
        })
        .expect("cursor payload serializes");
        let tag = self.mac(&payload).finalize().into_bytes();
        format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(&payload),
            URL_SAFE_NO_PAD.encode(tag)
        )
    }

    /// Decodes a cursor; tampered, malformed or older than 24 h at `now` → 1004.
    pub fn decode(&self, cursor: &str, now: i64) -> Result<CursorPosition, JsonApiError> {
        let invalid = |reason: &str| {
            tracing::debug!(reason, "cursor rejected");
            JsonApiError::new(ErrorCode::CursorExpired)
        };
        let (payload_b64, tag_b64) = cursor.split_once('.').ok_or_else(|| invalid("format"))?;
        let payload = URL_SAFE_NO_PAD
            .decode(payload_b64)
            .map_err(|_| invalid("payload_encoding"))?;
        let tag = URL_SAFE_NO_PAD
            .decode(tag_b64)
            .map_err(|_| invalid("tag_encoding"))?;
        self.mac(&payload)
            .verify_slice(&tag)
            .map_err(|_| invalid("signature"))?;
        let body: CursorPayload =
            serde_json::from_slice(&payload).map_err(|_| invalid("payload"))?;
        if now - body.iat > CURSOR_TTL_SECS || body.iat > now + 300 {
            return Err(invalid("expired"));
        }
        Ok(CursorPosition {
            sort_key: body.k,
            id: body.id,
        })
    }
}

/// Validated cursor parameters (dist and open API lists).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorParams {
    /// `None` for the first page.
    pub after: Option<CursorPosition>,
    pub limit: u32,
}

impl CursorParams {
    /// Validates raw query parameters at `now` (unix seconds).
    pub fn parse(
        query: &HashMap<String, String>,
        codec: &CursorCodec,
        now: i64,
    ) -> Result<Self, JsonApiError> {
        let limit = match query.get("limit") {
            None => DEFAULT_LIMIT,
            Some(v) => match v.parse::<u32>() {
                Ok(n) if (1..=MAX_LIMIT).contains(&n) => n,
                _ => return Err(JsonApiError::invalid_fields(&[("limit", "out_of_range")])),
            },
        };
        let after = match query.get("cursor").map(String::as_str) {
            None | Some("") => None,
            Some(c) => Some(codec.decode(c, now)?),
        };
        Ok(Self { after, limit })
    }
}

impl FromRequest for CursorParams {
    type Error = JsonApiError;
    type Future = Ready<Result<Self, Self::Error>>;

    fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
        let Some(codec) = req.app_data::<web::Data<CursorCodec>>() else {
            return ready(Err(JsonApiError::new(ErrorCode::General)));
        };
        let now = chrono::Utc::now().timestamp();
        ready(Self::parse(&query_map(req), codec, now))
    }
}

/// Body of a cursor list: `data.items[]` and `data.next_cursor` (`null` at the end).
#[derive(Debug, Clone, Serialize)]
pub struct CursorPage<T: Serialize> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn page_defaults_and_offset() {
        let p = PageParams::<CreatedAtOnly>::parse(&q(&[])).unwrap();
        assert_eq!((p.page, p.page_size), (1, DEFAULT_PAGE_SIZE));
        assert_eq!(p.sort.dir, SortDir::Desc);
        let p =
            PageParams::<CreatedAtOnly>::parse(&q(&[("page", "3"), ("page_size", "50")])).unwrap();
        assert_eq!(p.offset(), 100);
    }

    #[test]
    fn parse_sort_accepts_direction_and_rejects_unknown() {
        let f: &'static [&'static str] = &["created_at", "name"];
        assert_eq!(parse_sort("name:asc", f).unwrap().dir, SortDir::Asc);
        assert_eq!(parse_sort("name", f).unwrap().dir, SortDir::Desc);
        assert!(parse_sort("name:up", f).is_none());
        assert!(parse_sort("password", f).is_none());
    }

    #[test]
    fn codec_round_trip_and_debug_hides_key() {
        let codec = CursorCodec::from_server_secret(b"s");
        let pos = CursorPosition {
            sort_key: "2026-10-31T00:00:00Z".into(),
            id: "42".into(),
        };
        let c = codec.encode(&pos, 1_000);
        assert_eq!(codec.decode(&c, 1_000 + 60).unwrap(), pos);
        assert!(!format!("{codec:?}").contains("key: ["));
    }
}
