#![cfg(not(target_arch = "wasm32"))]

use mp_sdk_core::file_models::{ContentType, EncryptType, ParsedFileId};

#[test]
fn test_sdk_file_id_parsing_new_format() {
    let timestamp = 1704067200;
    // 6 bytes hash -> 12 hex chars
    let user_hash = "aabbccddeeff";
    let encrypt_type = EncryptType::AesGcm;
    let content_type = ContentType::Image;
    let file_uuid_hex = "550e8400e29b41d4a716446655440000"; // 32 hex chars

    let model = ParsedFileId {
        timestamp,
        app_id: 1001,
        user_hash: user_hash.to_string(),
        encrypt_type,
        content_type,
        bucket_fingerprint: mp_sdk_core::file_models::bucket_fingerprint("default"),
        file_uuid: file_uuid_hex.to_string(),
    };

    // Generate ID
    let id_str = model.to_file_id();
    println!("Generated SDK ID: {}", id_str);

    assert!(
        !id_str.is_empty(),
        "Generated SDK file ID should not be empty"
    );
    assert!(id_str.len() > 32);

    // Parse back
    let parsed = ParsedFileId::parse(&id_str).expect("Should parse new format");

    assert_eq!(parsed.timestamp, timestamp);
    assert_eq!(parsed.app_id, 1001);
    assert_eq!(parsed.user_hash, user_hash);
    assert!(matches!(parsed.encrypt_type, EncryptType::AesGcm));
    assert!(matches!(parsed.content_type, ContentType::Image));
    assert_eq!(parsed.file_uuid, file_uuid_hex);
}

#[test]
fn test_sdk_file_id_fallback_logic() {
    // If user_hash is NOT hex, should fallback to old format
    // Ensure components don't contain underscores, as OLD format relied on split('_')
    // and components (hex/uuid) naturally didn't have underscores.
    // Use hyphen to ensure length without breaking split logic.
    let timestamp = 1704067200;
    let user_hash = "longer-non-hex-user-hash-value-to-avoid-43-char-collision";
    let encrypt_type = EncryptType::None;
    let content_type = ContentType::Document;
    let file_uuid = "some-uuid-string-with-enough-length";

    let model = ParsedFileId {
        timestamp,
        app_id: 0,
        user_hash: user_hash.to_string(),
        encrypt_type,
        content_type,
        bucket_fingerprint: 0,
        file_uuid: file_uuid.to_string(),
    };

    let id_str = model.to_file_id();
    println!("Fallback ID: {}", id_str);

    // Should contain underscores
    assert!(id_str.contains('_'));

    // Parse it back (should use fallback parsing)
    let parsed = ParsedFileId::parse(&id_str).expect("Should parse fallback format");
    assert_eq!(parsed.user_hash, user_hash);
    assert_eq!(parsed.file_uuid, file_uuid);
}

#[test]
fn test_sdk_parse_legacy_string() {
    let old_id = "1704067200_legacyhash_0_4_LegacyUuid";
    let parsed = ParsedFileId::parse(old_id).expect("Should parse legacy string");

    assert_eq!(parsed.timestamp, 1704067200);
    assert_eq!(parsed.app_id, 0);
    assert_eq!(parsed.user_hash, "legacyhash");
    assert_eq!(parsed.file_uuid, "LegacyUuid");
    assert!(matches!(parsed.encrypt_type, EncryptType::None)); // 0 -> None
    assert!(matches!(parsed.content_type, ContentType::Document)); // 4 -> Document
}
