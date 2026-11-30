//! Wire layout for attachment identifiers shared by IM clients and hosts.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use uuid::Uuid;

/// Length of the 78-byte V5 layout when encoded as unpadded base64url.
pub const V5_FILE_ID_BASE64_LEN: usize = 104;

/// Supported binary file ID versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryFileIdVersion {
    V3,
    V4,
    V5,
}

/// Media metadata appended to the V5 identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileIdMedia {
    pub media_role: u8,
    pub relation_flags: u32,
    pub variant_type: u8,
    pub variant_param_hash: u64,
    pub source_uuid: Uuid,
}

/// Fixed-width fields decoded from a binary IM file identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BinaryFileId {
    pub version: BinaryFileIdVersion,
    pub timestamp: i64,
    pub app_id: i64,
    pub user_hash: [u8; 6],
    pub encrypt_type: u8,
    pub content_type: u8,
    pub bucket_fingerprint: u64,
    pub file_uuid: Uuid,
    pub media: Option<FileIdMedia>,
}

/// Parsed fields from an underscore-delimited legacy attachment identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LegacyFileId<'a> {
    pub timestamp: i64,
    pub user_hash: &'a str,
    pub encrypt_type: u8,
    pub content_type: u8,
    pub file_uuid: &'a str,
}

/// Reads the five legacy fields and preserves existing opaque text values.
pub fn parse_legacy_file_id(file_id: &str) -> Option<LegacyFileId<'_>> {
    let mut parts = file_id.split('_');
    let id = LegacyFileId {
        timestamp: parts.next()?.parse().ok()?,
        user_hash: parts.next()?,
        encrypt_type: parts.next()?.parse().ok()?,
        content_type: parts.next()?.parse().ok()?,
        file_uuid: parts.next()?,
    };
    parts.next().is_none().then_some(id)
}

/// Decodes the V3, V4 or V5 unpadded base64url layout.
pub fn parse_binary_file_id(file_id: &str) -> Option<BinaryFileId> {
    let bytes = URL_SAFE_NO_PAD.decode(file_id).ok()?;
    let (version, uuid_offset, bucket_fingerprint) = match bytes.len() {
        40 => (BinaryFileIdVersion::V3, 24, 0),
        len @ (48 | 78) => {
            let version = if len == 78 {
                BinaryFileIdVersion::V5
            } else {
                BinaryFileIdVersion::V4
            };
            (
                version,
                32,
                u64::from_be_bytes(bytes[24..32].try_into().ok()?),
            )
        }
        _ => return None,
    };
    let media = if version == BinaryFileIdVersion::V5 {
        Some(FileIdMedia {
            media_role: bytes[48],
            relation_flags: u32::from_be_bytes(bytes[49..53].try_into().ok()?),
            variant_type: bytes[53],
            variant_param_hash: u64::from_be_bytes(bytes[54..62].try_into().ok()?),
            source_uuid: Uuid::from_bytes(bytes[62..78].try_into().ok()?),
        })
    } else {
        None
    };
    Some(BinaryFileId {
        version,
        timestamp: i64::from_be_bytes(bytes[0..8].try_into().ok()?),
        app_id: i64::from_be_bytes(bytes[8..16].try_into().ok()?),
        user_hash: bytes[16..22].try_into().ok()?,
        encrypt_type: bytes[22],
        content_type: bytes[23],
        bucket_fingerprint,
        file_uuid: Uuid::from_bytes(bytes[uuid_offset..uuid_offset + 16].try_into().ok()?),
        media,
    })
}
