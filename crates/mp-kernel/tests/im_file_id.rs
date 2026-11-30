//! Stable attachment IDs read by both the IM host and the SDK.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use mp_kernel::im_file_id::{parse_binary_file_id, parse_legacy_file_id, BinaryFileIdVersion};

/// Base64url separators are valid even when they resemble the legacy format.
#[test]
fn should_decode_a_v5_identifier_with_four_underscores() {
    let wire = "AAAAAGWMuoAAAAAAAAAD6QEjRWeJqwACESIzRFVmd4gAAAN_h__K2QAAAAAAAAWpAQAAAAEBAAAAAAAAACoAESIzRFVmd4iZqrvM3e7_";
    let id = parse_binary_file_id(wire).unwrap();
    assert_eq!(id.version, BinaryFileIdVersion::V5);
    assert_eq!(id.timestamp, 1_703_721_600);
    assert_eq!(id.app_id, 1001);
    assert_eq!(id.user_hash, [1, 35, 69, 103, 137, 171]);
    assert_eq!((id.encrypt_type, id.content_type), (0, 2));
    assert_eq!(id.bucket_fingerprint, 0x1122334455667788);
    assert_eq!(id.file_uuid.as_u128(), 0x0000037f87ffcad900000000000005a9);
    let media = id.media.unwrap();
    assert_eq!((media.media_role, media.variant_type), (1, 1));
    assert_eq!(media.relation_flags, 1);
    assert_eq!(media.variant_param_hash, 42);
    assert_eq!(
        media.source_uuid.as_u128(),
        0x00112233445566778899aabbccddeeff
    );
}

/// V3 stores the UUID where V4 starts its additional bucket fingerprint.
#[test]
fn should_locate_binary_uuids_in_both_historical_layouts() {
    let mut prefix = [0; 24];
    prefix[8..16].copy_from_slice(&(-21_i64).to_be_bytes());
    prefix[22] = 255;
    let uuid = [23; 16];
    for (version, bucket) in [
        (BinaryFileIdVersion::V3, None),
        (BinaryFileIdVersion::V4, Some(29_u64)),
    ] {
        let mut wire = prefix.to_vec();
        if let Some(bucket) = bucket {
            wire.extend_from_slice(&bucket.to_be_bytes());
        }
        wire.extend_from_slice(&uuid);
        let id = parse_binary_file_id(&URL_SAFE_NO_PAD.encode(wire)).unwrap();
        assert_eq!(id.version, version);
        assert_eq!(id.app_id, -21);
        assert_eq!(id.encrypt_type, 255);
        assert_eq!(id.file_uuid.as_bytes(), &uuid);
        assert_eq!(id.bucket_fingerprint, bucket.unwrap_or_default());
        assert!(id.media.is_none());
    }
    assert!(parse_binary_file_id(&URL_SAFE_NO_PAD.encode([0; 39])).is_none());
}

/// Legacy hash and UUID fields remain opaque and the numeric fields stay bounded.
#[test]
fn should_preserve_legacy_opaque_fields_when_numeric_components_are_valid() {
    let id = parse_legacy_file_id("1704067200_legacyhash_0_4_LegacyUuid").unwrap();
    assert_eq!(id.timestamp, 1_704_067_200);
    assert_eq!((id.user_hash, id.file_uuid), ("legacyhash", "LegacyUuid"));
    assert_eq!((id.encrypt_type, id.content_type), (0, 4));
    assert!(parse_legacy_file_id("1_hash_256_4_uuid").is_none());
    assert!(parse_legacy_file_id("1_hash_0_4_uuid_extra").is_none());
}
