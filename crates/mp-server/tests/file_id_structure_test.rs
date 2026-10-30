use chrono::Utc;
use md5;
use mp_server::models::file::{
    bucket_fingerprint, generate_file_id, generate_file_id_v5, parse_file_id, parse_file_id_meta,
    AttachmentEncryptType, FileContentType, FileMediaRole, FileVariantType,
};
use uuid::Uuid;

#[test]
fn test_new_format_generation_and_parsing() {
    let user_id = 1001_i64;
    let encrypt_type = AttachmentEncryptType::AesGcm;
    let content_type = FileContentType::Image;

    // 1. Generate ID
    let generated_id = generate_file_id(1, user_id, encrypt_type, content_type, "default");

    println!("Generated ID: {}", generated_id);

    // Verify it is URL-safe Base64 (may contain '-' or '_') and not the old underscore-separated format
    assert!(
        generated_id.len() > 20,
        "Generated id should be reasonably long"
    );

    // 2. Parse ID
    let parsed = parse_file_id(&generated_id);
    assert!(parsed.is_some(), "Should parse successfully");

    let (p_ts, p_app_id, p_hash, p_enc, p_content, p_bucket_fp, p_uuid) = parsed.unwrap();

    // 3. Verify values
    // Timestamp should be very recent
    let now = Utc::now().timestamp();
    assert!(
        (p_ts - now).abs() < 5,
        "Timestamp should be within 5 seconds"
    );

    // User Hash
    // generate_file_id uses md5(user_id.to_be_bytes())[..6]
    let expected_hash_digest = md5::compute(user_id.to_be_bytes());
    let expected_hash_top6 = &expected_hash_digest[..6];
    let expected_hash_hex = hex::encode(expected_hash_top6);

    // parsed hash should match expected_hash_hex
    assert_eq!(
        p_hash, expected_hash_hex,
        "User hash hex string should match"
    );
    assert_eq!(p_app_id, 1, "app_id should be preserved");

    // Encrypt Type
    assert!(matches!(p_enc, AttachmentEncryptType::AesGcm));

    // Content Type
    println!("Parsed Content Type: {:?}", p_content);
    assert_eq!(p_bucket_fp, bucket_fingerprint("default"));

    // UUID: 新格式返回 16 bytes 的十六进制字符串（32 chars）
    assert_eq!(p_uuid.len(), 32, "UUID hex should be 32 chars");
    assert!(hex::decode(&p_uuid).is_ok(), "UUID hex should be valid");
}

#[test]
fn test_old_format_backward_compatibility() {
    let timestamp = 1704067200;
    let user_hash = "abc123def456"; // old format used string hash directly often
    let encrypt_type_u8 = 0; // None
    let content_type_u8 = 0; // Unknown?
    let file_uuid = Uuid::new_v4();
    // Old format uses whatever string was there. Often standard UUID string
    let file_uuid_str = file_uuid.to_string();

    // Construct old ID: timestamp_hash_encrypt_content_uuid
    let old_id = format!(
        "{}_{}_{}_{}_{}",
        timestamp, user_hash, encrypt_type_u8, content_type_u8, file_uuid_str
    );

    println!("Old ID: {}", old_id);

    // Parse
    let parsed = parse_file_id(&old_id);
    assert!(parsed.is_some(), "Should parse old format successfully");

    let (p_ts, p_app_id, p_hash, p_enc, _p_content, p_bucket_fp, p_uuid) = parsed.unwrap();

    assert_eq!(p_ts, timestamp);
    assert_eq!(p_app_id, 0); // legacy format has no app_id
    assert_eq!(p_hash, user_hash);
    assert!(matches!(p_enc, AttachmentEncryptType::None)); // 0 map to None
    assert_eq!(p_bucket_fp, 0);
    assert_eq!(p_uuid, file_uuid_str);
}

#[test]
fn test_v5_media_file_id_generation_and_parsing() {
    let file_id = generate_file_id_v5(
        7,
        1001,
        AttachmentEncryptType::AesGcm,
        FileContentType::Video,
        "videos",
        FileMediaRole::Original,
        0b0000_0001,
        FileVariantType::Original,
        0x1122_3344_5566_7788,
        Uuid::parse_str("018f6d0a-8d5f-7b7a-9a1e-8c9a7f000001").unwrap(),
    );

    let meta = parse_file_id_meta(&file_id).expect("parse v5 media file id");
    assert_eq!(
        meta.format,
        mp_server::models::file::FileIdFormat::SdkV5Media
    );
    assert_eq!(meta.app_id, 7);
    assert_eq!(meta.encrypt_type, AttachmentEncryptType::AesGcm);
    assert_eq!(meta.content_type, FileContentType::Video);
    assert_eq!(meta.bucket_fingerprint, bucket_fingerprint("videos"));
    assert_eq!(meta.media_role, Some(FileMediaRole::Original));
    assert_eq!(meta.relation_flags, Some(0b0000_0001));
    assert_eq!(meta.variant_type, Some(FileVariantType::Original));
    assert_eq!(meta.variant_param_hash, Some(0x1122_3344_5566_7788));
    assert_eq!(
        meta.source_uuid,
        Some("018f6d0a-8d5f-7b7a-9a1e-8c9a7f000001".to_string())
    );

    let legacy_tuple = parse_file_id(&file_id).expect("v5 remains compatible with tuple parser");
    assert_eq!(legacy_tuple.1, 7);
    assert_eq!(legacy_tuple.3, AttachmentEncryptType::AesGcm);
    assert_eq!(legacy_tuple.4, FileContentType::Video);
    assert_eq!(legacy_tuple.5, bucket_fingerprint("videos"));
}
