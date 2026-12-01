//! File identifier metadata returned by the IM upload RPC.

use im_protocol::protocol::{
    FileContentTypeValue, FileEncryptTypeValue, FileIdFormatValue, FileIdMeta, FileMediaRoleValue,
    FileVariantTypeValue,
};
use mp_kernel::im_file_id::{parse_binary_file_id, parse_legacy_file_id, BinaryFileIdVersion};

/// Builds the wire metadata for a legacy or binary IM file identifier.
pub fn file_id_meta(file_id: &str) -> Option<FileIdMeta> {
    let (format, timestamp, user_hash, encrypt_type, content_type, file_uuid, media) =
        if let Some(id) = parse_legacy_file_id(file_id) {
            (
                FileIdFormatValue::FileIdFormatLegacyV1Underscore,
                id.timestamp,
                id.user_hash.into(),
                id.encrypt_type,
                id.content_type,
                id.file_uuid.into(),
                None,
            )
        } else {
            let id = parse_binary_file_id(file_id)?;
            let format = match id.version {
                BinaryFileIdVersion::V3 => FileIdFormatValue::FileIdFormatSdkV3Base64url40bAppid,
                BinaryFileIdVersion::V4 => {
                    FileIdFormatValue::FileIdFormatSdkV4Base64url48bAppidBucket
                }
                BinaryFileIdVersion::V5 => FileIdFormatValue::FileIdFormatSdkV5Base64urlMedia,
            };
            (
                format,
                id.timestamp,
                hex::encode(id.user_hash),
                id.encrypt_type,
                id.content_type,
                id.file_uuid.simple().to_string(),
                id.media,
            )
        };

    // The protobuf enums reserve zero for unspecified; the identifier's tags start at zero.
    let encrypt_type = FileEncryptTypeValue::try_from(i32::from(encrypt_type) + 1)
        .unwrap_or(FileEncryptTypeValue::FileEncryptTypeNone);
    let content_type = FileContentTypeValue::try_from(i32::from(content_type) + 1)
        .unwrap_or(FileContentTypeValue::FileContentTypeUnknown);
    Some(FileIdMeta {
        file_id: file_id.to_owned(),
        format: format as i32,
        timestamp: Some(timestamp),
        user_hash_hex: Some(user_hash),
        encrypt_type: Some(encrypt_type as i32),
        content_type: Some(content_type as i32),
        file_uuid_hex: Some(file_uuid),
        media_role: media.map(|media| {
            FileMediaRoleValue::try_from(i32::from(media.media_role))
                .unwrap_or(FileMediaRoleValue::FileMediaRoleUnspecified) as i32
        }),
        relation_flags: media.map(|media| media.relation_flags),
        variant_type: media.map(|media| {
            FileVariantTypeValue::try_from(i32::from(media.variant_type))
                .unwrap_or(FileVariantTypeValue::FileVariantTypeUnspecified) as i32
        }),
        variant_param_hash: media.map(|media| media.variant_param_hash),
        source_uuid: media.map(|media| media.source_uuid.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    use uuid::Uuid;

    /// Legacy file identifiers keep their opaque text and established unknown-tag defaults.
    #[test]
    fn file_metadata_preserves_legacy_fields() {
        let file_id = "1700000123_OpaqueHash_255_255_UnparsedUuid";
        assert_eq!(
            file_id_meta(file_id),
            Some(FileIdMeta {
                file_id: file_id.into(),
                format: FileIdFormatValue::FileIdFormatLegacyV1Underscore as i32,
                timestamp: Some(1_700_000_123),
                user_hash_hex: Some("OpaqueHash".into()),
                encrypt_type: Some(FileEncryptTypeValue::FileEncryptTypeNone as i32),
                content_type: Some(FileContentTypeValue::FileContentTypeUnknown as i32),
                file_uuid_hex: Some("UnparsedUuid".into()),
                ..Default::default()
            })
        );
        assert_eq!(file_id_meta("1_hash_0_0_uuid_extra"), None);
        assert_eq!(file_id_meta(""), None);
    }

    /// All three binary layouts preserve the original wire fields and V5 enum presence.
    #[test]
    fn file_metadata_projects_binary_formats_and_media() {
        let file_uuid = Uuid::from_u128(0x018f6d0a8d5f7b7a9a1e8c9a7f000201);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&1_700_000_123_i64.to_be_bytes());
        bytes.extend_from_slice(&41_i64.to_be_bytes());
        bytes.extend_from_slice(&[0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 2, 7]);
        let mut v3 = bytes.clone();
        v3.extend_from_slice(file_uuid.as_bytes());
        bytes.extend_from_slice(&82_u64.to_be_bytes());
        bytes.extend_from_slice(file_uuid.as_bytes());
        let v4 = bytes.clone();
        bytes.push(3);
        bytes.extend_from_slice(&0x102_u32.to_be_bytes());
        bytes.push(31);
        bytes.extend_from_slice(&0x1234_u64.to_be_bytes());
        bytes.extend_from_slice(Uuid::nil().as_bytes());

        for (bytes, format) in [
            (v3, FileIdFormatValue::FileIdFormatSdkV3Base64url40bAppid),
            (
                v4,
                FileIdFormatValue::FileIdFormatSdkV4Base64url48bAppidBucket,
            ),
            (
                bytes.clone(),
                FileIdFormatValue::FileIdFormatSdkV5Base64urlMedia,
            ),
        ] {
            let file_id = URL_SAFE_NO_PAD.encode(bytes);
            let media = format == FileIdFormatValue::FileIdFormatSdkV5Base64urlMedia;
            assert_eq!(
                file_id_meta(&file_id),
                Some(FileIdMeta {
                    file_id,
                    format: format as i32,
                    timestamp: Some(1_700_000_123),
                    user_hash_hex: Some("0123456789ab".into()),
                    encrypt_type: Some(FileEncryptTypeValue::FileEncryptTypeAesGcm as i32),
                    content_type: Some(FileContentTypeValue::FileContentTypeGif as i32),
                    file_uuid_hex: Some(file_uuid.simple().to_string()),
                    media_role: media.then_some(FileMediaRoleValue::FileMediaRoleThumbnail as i32),
                    relation_flags: media.then_some(0x102),
                    variant_type: media
                        .then_some(FileVariantTypeValue::FileVariantTypeWebmFrameSequence as i32),
                    variant_param_hash: media.then_some(0x1234),
                    source_uuid: media.then(|| Uuid::nil().to_string()),
                })
            );
        }
        bytes[48] = u8::MAX;
        bytes[53] = 29;
        let meta = file_id_meta(&URL_SAFE_NO_PAD.encode(bytes)).expect("V5 accepts unknown tags");
        assert_eq!(
            meta.media_role,
            Some(FileMediaRoleValue::FileMediaRoleUnspecified as i32)
        );
        assert_eq!(
            meta.variant_type,
            Some(FileVariantTypeValue::FileVariantTypeUnspecified as i32)
        );
    }
}
