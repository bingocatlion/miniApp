//! Lexical checks before a Dimina path can reach a platform resolver.

use mp_kernel::ids::PublicIdKind;
use percent_encoding::percent_decode_str;
use serde_json::{Map, Value};

use super::Rejection;
use crate::{AppNamespace, SdkError, SdkResult};

const RESERVED_SCHEMES: &[&str] = &[
    "about",
    "blob",
    "content",
    "data",
    "dimina",
    "file",
    "ftp",
    "http",
    "https",
    "internal",
    "javascript",
    "resource",
    "ws",
    "wss",
];

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct VirtualFilePrefix(String);

impl VirtualFilePrefix {
    /// Matches Dimina's custom scheme rules for trusted host configuration.
    pub(crate) fn new(prefix: &str) -> SdkResult<Self> {
        let normalized = prefix.trim().to_ascii_lowercase();
        let legal_scheme = normalized.strip_suffix("://").is_some_and(|scheme| {
            scheme.starts_with(|character: char| character.is_ascii_lowercase())
                && scheme.bytes().all(|byte| {
                    byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"+.-".contains(&byte)
                })
                && !RESERVED_SCHEMES.contains(&scheme)
        });
        if !legal_scheme {
            return Err(SdkError::ConfigurationError(
                "virtualFilePrefix must be a custom URI scheme ending in ://".into(),
            ));
        }
        Ok(Self(normalized))
    }

    /// Checks only fields that the protocol defines as local filesystem paths.
    pub(super) fn check(
        &self,
        event: &str,
        parameters: &Map<String, Value>,
        namespace: &AppNamespace,
    ) -> Result<(), Rejection> {
        let field = match event {
            "MPFile.upload"
            | "MPMedia.compressImage"
            | "MPMedia.compressVideo"
            | "MPMedia.transcode"
            | "MPMedia.animationLoad" => "path",
            "MPFile.download" => "to",
            "MPP2P.send" => "file_path",
            _ => return Ok(()),
        };
        let Some(path) = parameters.get(field) else {
            return Ok(());
        };
        let path = path.as_str().ok_or(Rejection::InvalidField(field))?;
        if self.contains(path, namespace) {
            return Ok(());
        }
        tracing::debug!(event, field, "host bridge rejected virtual path");
        Err(Rejection::InvalidVirtualPath)
    }

    /// Accepts only virtual paths whose decoded components belong to the application.
    pub(crate) fn contains(&self, path: &str, namespace: &AppNamespace) -> bool {
        path.strip_prefix(self.0.as_str()).is_some_and(|relative| {
            relative
                .split('/')
                .all(|segment| valid_segment(segment, namespace.app_id()))
        })
    }
}

/// Checks raw and decoded components without rewriting the path passed to Dimina.
fn valid_segment(raw: &str, app_id: &str) -> bool {
    if raw
        .split('%')
        .skip(1)
        .any(|part| !starts_with_hex_pair(part))
    {
        return false;
    }
    let Ok(decoded) = percent_decode_str(raw).decode_utf8() else {
        return false;
    };
    !decoded.is_empty()
        && !decoded.ends_with(['.', ' '])
        && !decoded.contains(|character: char| {
            character.is_control() || matches!(character, '/' | '\\' | ':' | '?' | '#')
        })
        && !decoded.split('%').skip(1).any(starts_with_hex_pair)
        && !names_other_application(&decoded, app_id)
}

/// Recognizes public app IDs even on filesystems that fold their ASCII case.
fn names_other_application(segment: &str, app_id: &str) -> bool {
    if segment == app_id || segment.len() != app_id.len() {
        return false;
    }
    let Some(prefix) = segment.get(..7) else {
        return false;
    };
    prefix.eq_ignore_ascii_case("mp_app_")
        && PublicIdKind::MiniApp
            .decode(&format!("mp_app_{}", segment[7..].to_ascii_uppercase()))
            .is_some()
}

/// Identifies a complete percent escape so incomplete or nested escapes can be rejected.
fn starts_with_hex_pair(part: &str) -> bool {
    part.as_bytes()
        .get(..2)
        .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
}
