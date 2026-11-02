//! Request fingerprint: which `request_id` a write carries and the normalized `request_hash`
//! (`reliable-processing` spec「幂等键接收」, f2 design §7).
//!
//! `request_id` comes from the JSON body field, the form field (urlencoded or multipart) or the
//! `X-Request-Id` header, in that order; only a UUID v7 takes part in idempotency.
//! `request_hash = sha256(method ‖ path ‖ canonical body without request_id)`, where the canonical
//! body is sorted-key JSON, sorted form pairs, or for multipart the sorted non-file fields plus
//! each file's name, filename and sha256.

use crate::middleware::request_id::accept_client_id;
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Body / form field that carries the request id.
pub const REQUEST_ID_FIELD: &str = "request_id";

/// Idempotency identity of one write request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint {
    pub request_id: Uuid,
    pub request_hash: [u8; 32],
}

/// Body encodings the fingerprint understands.
#[derive(Debug, Clone, PartialEq, Eq)]
enum BodyKind {
    Json,
    UrlEncoded,
    Multipart(String),
    Other,
}

fn body_kind(content_type: &str) -> BodyKind {
    let mut parts = content_type.split(';').map(str::trim);
    let mime = parts.next().unwrap_or("").to_ascii_lowercase();
    match mime.as_str() {
        "application/x-www-form-urlencoded" => BodyKind::UrlEncoded,
        "multipart/form-data" => parts
            .find_map(|p| {
                let (k, v) = p.split_once('=')?;
                k.trim()
                    .eq_ignore_ascii_case("boundary")
                    .then(|| v.trim().trim_matches('"').to_string())
            })
            .filter(|b| !b.is_empty())
            .map_or(BodyKind::Other, BodyKind::Multipart),
        m if m == "application/json" || m.ends_with("+json") => BodyKind::Json,
        // A body without a content type is treated as JSON when it parses (catalog methods are JSON).
        "" => BodyKind::Json,
        _ => BodyKind::Other,
    }
}

/// Fingerprint of a write request, or `None` when it carries no UUID v7 request id (such a
/// request is executed normally and never replayed).
pub fn fingerprint(
    method: &str,
    path: &str,
    content_type: &str,
    body: &[u8],
    header_id: Option<&str>,
) -> Option<Fingerprint> {
    let (body_id, canonical) = match body_kind(content_type) {
        BodyKind::Json => json_canonical(body),
        BodyKind::UrlEncoded => urlencoded_canonical(body),
        BodyKind::Multipart(boundary) => multipart_canonical(body, &boundary),
        BodyKind::Other => (None, body.to_vec()),
    };
    let raw = body_id.or_else(|| header_id.map(str::to_owned));
    let request_id = raw
        .as_deref()
        .and_then(accept_client_id)
        .and_then(|id| Uuid::parse_str(&id).ok());
    tracing::debug!(
        method,
        path,
        content_type,
        given = raw.is_some(),
        accepted = request_id.is_some(),
        "idempotency fingerprint"
    );
    let request_id = request_id?;
    let mut hasher = Sha256::new();
    hasher.update(method.to_ascii_uppercase().as_bytes());
    hasher.update(b"\n");
    hasher.update(path.as_bytes());
    hasher.update(b"\n");
    hasher.update(&canonical);
    Some(Fingerprint {
        request_id,
        request_hash: hasher.finalize().into(),
    })
}

/// JSON body: `request_id` field and the sorted-key serialization without it. A body that is not
/// JSON hashes as raw bytes.
fn json_canonical(body: &[u8]) -> (Option<String>, Vec<u8>) {
    let Ok(mut value) = serde_json::from_slice::<serde_json::Value>(body) else {
        return (None, body.to_vec());
    };
    let id = match value.as_object_mut() {
        Some(map) => map.remove(REQUEST_ID_FIELD).map(|v| match v {
            serde_json::Value::String(s) => s,
            other => other.to_string(),
        }),
        None => None,
    };
    let mut out = String::new();
    write_canonical_json(&value, &mut out);
    (id, out.into_bytes())
}

/// Serializes `value` with object keys sorted at every level.
pub fn write_canonical_json(value: &serde_json::Value, out: &mut String) {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::Value::String(k.clone()).to_string());
                out.push(':');
                write_canonical_json(&map[k], out);
            }
            out.push('}');
        }
        serde_json::Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical_json(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// Urlencoded form: `request_id` pair and the sorted remaining pairs.
fn urlencoded_canonical(body: &[u8]) -> (Option<String>, Vec<u8>) {
    let Ok(mut pairs) = serde_urlencoded::from_bytes::<Vec<(String, String)>>(body) else {
        return (None, body.to_vec());
    };
    let id = pairs
        .iter()
        .position(|(k, _)| k == REQUEST_ID_FIELD)
        .map(|i| pairs.remove(i).1);
    pairs.retain(|(k, _)| k != REQUEST_ID_FIELD);
    pairs.sort();
    let canonical = serde_urlencoded::to_string(&pairs).unwrap_or_default();
    (id, canonical.into_bytes())
}

/// One multipart part.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Part {
    name: String,
    filename: Option<String>,
    content: Vec<u8>,
}

/// Multipart form: `request_id` field and a canonical list of the other fields plus the
/// sha256 of every file. A body that does not parse hashes as raw bytes.
fn multipart_canonical(body: &[u8], boundary: &str) -> (Option<String>, Vec<u8>) {
    let Some(parts) = multipart_parts(body, boundary) else {
        return (None, body.to_vec());
    };
    let mut id = None;
    let mut entries: Vec<serde_json::Value> = Vec::new();
    for part in parts {
        match part.filename {
            Some(filename) => entries.push(serde_json::json!({
                "name": part.name,
                "filename": filename,
                "sha256": hex::encode(Sha256::digest(&part.content)),
            })),
            None if part.name == REQUEST_ID_FIELD => {
                id = Some(String::from_utf8_lossy(&part.content).trim().to_string());
            }
            None => entries.push(serde_json::json!({
                "name": part.name,
                "value": String::from_utf8_lossy(&part.content),
            })),
        }
    }
    let mut keyed: Vec<(String, serde_json::Value)> = entries
        .into_iter()
        .map(|e| {
            let mut s = String::new();
            write_canonical_json(&e, &mut s);
            (s, e)
        })
        .collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0));
    let canonical = format!(
        "[{}]",
        keyed
            .into_iter()
            .map(|(s, _)| s)
            .collect::<Vec<_>>()
            .join(",")
    );
    (id, canonical.into_bytes())
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (from..=hay.len() - needle.len()).find(|&i| &hay[i..i + needle.len()] == needle)
}

/// Splits a `multipart/form-data` body (RFC 7578) into parts; `None` when it is malformed.
fn multipart_parts(body: &[u8], boundary: &str) -> Option<Vec<Part>> {
    // Every delimiter but the first is preceded by CRLF; prefixing one makes them uniform.
    let mut data = b"\r\n".to_vec();
    data.extend_from_slice(body);
    let delimiter = [b"\r\n--".as_slice(), boundary.as_bytes()].concat();
    let mut positions = Vec::new();
    let mut at = 0;
    while let Some(p) = find(&data, &delimiter, at) {
        positions.push(p);
        at = p + delimiter.len();
    }
    if positions.len() < 2 {
        return None;
    }
    let mut parts = Vec::new();
    for pair in positions.windows(2) {
        let segment = &data[pair[0] + delimiter.len()..pair[1]];
        // Rest of the delimiter line (transport padding), then headers, blank line, content.
        let line_end = find(segment, b"\r\n", 0)?;
        let segment = &segment[line_end + 2..];
        let header_end = find(segment, b"\r\n\r\n", 0)?;
        let headers = String::from_utf8_lossy(&segment[..header_end]);
        let content = segment[header_end + 4..].to_vec();
        let disposition = headers
            .split("\r\n")
            .find(|h| h.to_ascii_lowercase().starts_with("content-disposition:"))?
            .to_string();
        parts.push(Part {
            name: disposition_param(&disposition, "name")?,
            filename: disposition_param(&disposition, "filename"),
            content,
        });
    }
    // The last delimiter must close the body (`--boundary--`).
    let tail = &data[positions[positions.len() - 1] + delimiter.len()..];
    tail.starts_with(b"--").then_some(parts)
}

/// `name="…"` / `filename="…"` parameter of a `Content-Disposition` header.
fn disposition_param(header: &str, param: &str) -> Option<String> {
    header.split(';').skip(1).find_map(|p| {
        let (k, v) = p.trim().split_once('=')?;
        k.trim()
            .eq_ignore_ascii_case(param)
            .then(|| v.trim().trim_matches('"').to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v7() -> String {
        Uuid::now_v7().to_string()
    }

    fn multipart(boundary: &str, parts: &[(&str, Option<&str>, &str)]) -> Vec<u8> {
        let mut out = String::new();
        for (name, filename, content) in parts {
            out.push_str(&format!("--{boundary}\r\n"));
            match filename {
                Some(f) => out.push_str(&format!(
                    "Content-Disposition: form-data; name=\"{name}\"; filename=\"{f}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
                )),
                None => out.push_str(&format!(
                    "Content-Disposition: form-data; name=\"{name}\"\r\n\r\n"
                )),
            }
            out.push_str(content);
            out.push_str("\r\n");
        }
        out.push_str(&format!("--{boundary}--\r\n"));
        out.into_bytes()
    }

    #[test]
    fn json_request_id_is_taken_from_body_and_excluded_from_hash() {
        let id = v7();
        let a = format!(r#"{{"request_id":"{id}","b":1,"a":{{"y":2,"x":1}}}}"#);
        let b = r#"{"a":{"x":1,"y":2},"b":1}"#;
        let fa = fingerprint("POST", "/p", "application/json", a.as_bytes(), None).unwrap();
        assert_eq!(fa.request_id.to_string(), id);
        let other = v7();
        let fb = fingerprint("POST", "/p", "application/json", b.as_bytes(), Some(&other)).unwrap();
        assert_eq!(
            fa.request_hash, fb.request_hash,
            "key order and request_id do not matter"
        );
    }

    #[test]
    fn header_is_used_when_body_has_no_request_id() {
        let id = v7();
        let f = fingerprint("POST", "/p", "application/json", b"{}", Some(&id)).unwrap();
        assert_eq!(f.request_id.to_string(), id);
    }

    #[test]
    fn non_v7_ids_do_not_take_part() {
        let v4 = Uuid::new_v4().to_string();
        assert!(fingerprint("POST", "/p", "application/json", b"{}", Some(&v4)).is_none());
        assert!(fingerprint("POST", "/p", "application/json", b"{}", Some("123")).is_none());
        assert!(fingerprint("POST", "/p", "application/json", b"{}", None).is_none());
        let body = r#"{"request_id":"123"}"#;
        assert!(fingerprint("POST", "/p", "application/json", body.as_bytes(), None).is_none());
    }

    #[test]
    fn method_path_and_body_change_the_hash() {
        let id = v7();
        let h = |m: &str, p: &str, b: &str| {
            fingerprint(m, p, "application/json", b.as_bytes(), Some(&id))
                .unwrap()
                .request_hash
        };
        let base = h("POST", "/p", r#"{"a":1}"#);
        assert_ne!(base, h("PUT", "/p", r#"{"a":1}"#));
        assert_ne!(base, h("POST", "/q", r#"{"a":1}"#));
        assert_ne!(base, h("POST", "/p", r#"{"a":2}"#));
        assert_eq!(base, h("post", "/p", r#"{ "a" : 1 }"#));
    }

    #[test]
    fn urlencoded_form_field_and_pair_order() {
        let id = v7();
        let a = format!("b=2&request_id={id}&a=1");
        let fa = fingerprint(
            "POST",
            "/p",
            "application/x-www-form-urlencoded",
            a.as_bytes(),
            None,
        )
        .unwrap();
        assert_eq!(fa.request_id.to_string(), id);
        let fb = fingerprint(
            "POST",
            "/p",
            "application/x-www-form-urlencoded; charset=utf-8",
            b"a=1&b=2",
            Some(&id),
        )
        .unwrap();
        assert_eq!(fa.request_hash, fb.request_hash);
    }

    #[test]
    fn multipart_field_files_hash_by_content() {
        let id = v7();
        let ct = "multipart/form-data; boundary=XyZ";
        let a = multipart(
            "XyZ",
            &[
                ("request_id", None, &id),
                ("title", None, "t"),
                ("pkg", Some("a.zip"), "BYTES"),
            ],
        );
        let fa = fingerprint("POST", "/p", ct, &a, None).unwrap();
        assert_eq!(fa.request_id.to_string(), id);
        // Same fields in another order, request id in the header.
        let b = multipart(
            "XyZ",
            &[("pkg", Some("a.zip"), "BYTES"), ("title", None, "t")],
        );
        assert_eq!(
            fingerprint("POST", "/p", ct, &b, Some(&id))
                .unwrap()
                .request_hash,
            fa.request_hash
        );
        // Different file content changes the hash.
        let c = multipart(
            "XyZ",
            &[("title", None, "t"), ("pkg", Some("a.zip"), "OTHER")],
        );
        assert_ne!(
            fingerprint("POST", "/p", ct, &c, Some(&id))
                .unwrap()
                .request_hash,
            fa.request_hash
        );
    }

    #[test]
    fn multipart_parser_handles_quoted_boundary_and_rejects_truncation() {
        let body = multipart("b-1", &[("x", None, "line1\r\nline2")]);
        let parts = multipart_parts(&body, "b-1").unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].content, b"line1\r\nline2");
        assert_eq!(
            body_kind("multipart/form-data; boundary=\"b-1\""),
            BodyKind::Multipart("b-1".into())
        );
        let truncated = &body[..body.len() - 8];
        assert!(multipart_parts(truncated, "b-1").is_none());
        assert_eq!(body_kind("multipart/form-data"), BodyKind::Other);
    }

    #[test]
    fn other_bodies_hash_raw_bytes() {
        let id = v7();
        let a = fingerprint("POST", "/p", "application/octet-stream", b"abc", Some(&id)).unwrap();
        let b = fingerprint("POST", "/p", "application/octet-stream", b"abd", Some(&id)).unwrap();
        assert_ne!(a.request_hash, b.request_hash);
        // Invalid JSON falls back to raw bytes too.
        assert!(fingerprint("POST", "/p", "application/json", b"{", Some(&id)).is_some());
    }

    #[test]
    fn canonical_json_sorts_nested_keys() {
        let v: serde_json::Value =
            serde_json::from_str(r#"{"b":[{"d":1,"c":2}],"a":"x"}"#).unwrap();
        let mut s = String::new();
        write_canonical_json(&v, &mut s);
        assert_eq!(s, r#"{"a":"x","b":[{"c":2,"d":1}]}"#);
    }
}
