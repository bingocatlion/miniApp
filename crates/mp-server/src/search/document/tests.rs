use super::*;
use serde_json::json;

/// Builds a complete row using the same column shape as the PostgreSQL projection.
fn miniapp_row() -> MiniAppRow {
    MiniAppRow {
        id: Uuid::from_u128(1),
        tenant_id: Uuid::from_u128(2),
        app_id: "mp_app_demo".into(),
        app_alias: Some("demo".into()),
        org_id: Uuid::from_u128(3),
        name: "示例".into(),
        description: Some("猫".repeat(2001)),
        category: Some("utility".into()),
        tags: vec!["demo".into()],
        host_app_ids: vec![Uuid::from_u128(4)],
        listing: "listed".into(),
        state: "active".into(),
        version_name: Some("1.2.3".into()),
        version_code: Some(1042),
        launch_30d: 17,
        updated_at: DateTime::from_timestamp(1_790_000_123, 500_000_000).unwrap(),
    }
}

/// Preserves the selected localized fields and truncates descriptions at Unicode character boundaries.
#[test]
fn should_build_miniapp_with_bounded_default_and_localized_descriptions() {
    let translations = [
        MiniAppTranslationRow {
            locale: "en-GB".into(),
            name: "British name".into(),
            description: Some("British description".into()),
        },
        MiniAppTranslationRow {
            locale: "en-US".into(),
            name: "Selected name".into(),
            description: Some("🧪".repeat(2002)),
        },
        MiniAppTranslationRow {
            locale: "ja-JP".into(),
            name: "テスト".into(),
            description: None,
        },
    ];
    let locales = ["en-US", "en-GB", "ja-JP"].map(str::to_owned);

    let result = DocBuilder::miniapp(miniapp_row(), &translations, &locales, 81).unwrap();

    assert_eq!(
        result,
        DocumentChange::Upsert {
            id: Uuid::from_u128(1),
            document: json!({
                "id": Uuid::from_u128(1), "tenant_id": Uuid::from_u128(2),
                "app_id": "mp_app_demo", "app_alias": "demo", "org_id": Uuid::from_u128(3),
                "name": "示例", "description": "猫".repeat(2000), "category": "utility",
                "tags": ["demo"], "host_app_ids": [Uuid::from_u128(4)],
                "listing": "listed", "state": "active", "version_name": "1.2.3",
                "version_code": 1042, "launch_30d": 17, "updated_at": 1_790_000_123,
                "generation": 81,
                "name_en": "Selected name", "description_en": "🧪".repeat(2000), "name_ja": "テスト"
            }),
        }
    );
}

/// A tombstone produces a deletion even when its unneeded translation options are invalid.
#[test]
fn should_delete_a_tombstoned_miniapp_without_building_its_payload() {
    let mut row = miniapp_row();
    row.state = "tombstoned".into();
    let id = row.id;

    let change = DocBuilder::miniapp(row, &[], &["".into()], 82).unwrap();

    assert_eq!(change, DocumentChange::Delete { id });
}

/// Applies the limit to the serialized JSON, including characters expanded by escaping.
#[test]
fn should_accept_65536_wire_bytes_and_reject_65537() {
    const LIMIT: usize = 65_536;
    let without_description = || MiniAppRow {
        description: None,
        ..miniapp_row()
    };
    let mut base = without_description();
    base.name.clear();
    let DocumentChange::Upsert { document, .. } = DocBuilder::miniapp(base, &[], &[], 83).unwrap()
    else {
        panic!("active row must produce an upsert");
    };
    let base_len = serde_json::to_vec(&document).unwrap().len();
    let remaining = LIMIT - base_len;
    let mut name = "\"".repeat(remaining / 2);
    name.push_str(&"a".repeat(remaining % 2));

    let mut at_limit = without_description();
    at_limit.name = name.clone();
    let DocumentChange::Upsert { document, .. } =
        DocBuilder::miniapp(at_limit, &[], &[], 83).unwrap()
    else {
        panic!("the exact byte limit must be accepted");
    };
    assert_eq!(serde_json::to_vec(&document).unwrap().len(), LIMIT);

    let mut oversized = without_description();
    name.push('a');
    oversized.name = name;
    assert!(matches!(
        DocBuilder::miniapp(oversized, &[], &[], 83),
        Err(SearchError::DocumentTooLarge {
            actual_bytes: 65_537,
            max_bytes: LIMIT
        })
    ));

    let description_prefix = "猫\"";
    let description_bytes = serde_json::to_vec(&json!({"description": description_prefix}))
        .unwrap()
        .len()
        - 1;
    let mut trimmable = without_description();
    trimmable.name = "a".repeat(remaining - description_bytes);
    trimmable.description = Some(format!("{description_prefix}🧪tail"));
    let DocumentChange::Upsert { document, .. } =
        DocBuilder::miniapp(trimmable, &[], &[], 83).unwrap()
    else {
        panic!("a trimmable description must still yield an upsert");
    };
    assert_eq!(document["description"], description_prefix);
    assert_eq!(serde_json::to_vec(&document).unwrap().len(), LIMIT);
}

/// When localized text exhausts the budget, keeps the default description and localized name.
#[test]
fn should_remove_localized_description_before_shortening_the_default() {
    let row_with_description = || MiniAppRow {
        description: Some("默认".into()),
        ..miniapp_row()
    };
    let locale = ["en-US".into()];
    let mut translations = [MiniAppTranslationRow {
        locale: "en-US".into(),
        name: "Localized name".into(),
        description: None,
    }];
    let DocumentChange::Upsert { document, .. } =
        DocBuilder::miniapp(row_with_description(), &translations, &locale, 84).unwrap()
    else {
        panic!("active row must produce an upsert");
    };
    let mut row = row_with_description();
    row.name
        .push_str(&"a".repeat(65_536 - serde_json::to_vec(&document).unwrap().len()));
    translations[0].description = Some("🧪".repeat(100));

    let DocumentChange::Upsert { document, .. } =
        DocBuilder::miniapp(row, &translations, &locale, 84).unwrap()
    else {
        panic!("localized text must fit by dropping the localized description");
    };

    assert_eq!(document["description"], "默认");
    assert_eq!(document["name_en"], "Localized name");
    assert!(document.get("description_en").is_none());
    assert_eq!(serde_json::to_vec(&document).unwrap().len(), 65_536);
}

/// Preserves the version and organization fields while mapping their tombstones to deletion.
#[test]
fn should_project_versions_and_orgs_with_their_current_lifecycle() {
    let now = DateTime::from_timestamp(1_790_000_123, 999_000_000).unwrap();
    let version = || VersionRow {
        id: Uuid::from_u128(5),
        tenant_id: Uuid::from_u128(2),
        miniapp_id: Uuid::from_u128(1),
        org_id: Uuid::from_u128(3),
        app_id: "mp_app_demo".into(),
        app_name: "Demo".into(),
        version_name: "1.2.3".into(),
        version_code: Some(1042),
        state: "approved".into(),
        submitted_by: 42,
        submitted_at: Some(now),
        updated_at: now,
        app_tombstoned: false,
    };
    let org = || OrgRow {
        id: Uuid::from_u128(3),
        tenant_id: Uuid::from_u128(2),
        org_ref: "org_demo".into(),
        name: "Demo organization".into(),
        state: "active".into(),
        owner_name: "Demo owner".into(),
        company: None,
        updated_at: now,
    };

    assert_eq!(
        DocBuilder::version(version(), 85).unwrap(),
        DocumentChange::Upsert {
            id: Uuid::from_u128(5),
            document: json!({
                "id": Uuid::from_u128(5), "tenant_id": Uuid::from_u128(2), "miniapp_id": Uuid::from_u128(1), "org_id": Uuid::from_u128(3),
                "app_id": "mp_app_demo", "app_name": "Demo", "version_name": "1.2.3", "version_code":1042, "state": "approved",
                "submitted_by": 42, "submitted_at": 1_790_000_123, "updated_at": 1_790_000_123, "generation": 85
            }),
        }
    );
    assert_eq!(
        DocBuilder::org(org(), 86).unwrap(),
        DocumentChange::Upsert {
            id: Uuid::from_u128(3),
            document: json!({
                "id": Uuid::from_u128(3), "tenant_id": Uuid::from_u128(2), "org_ref": "org_demo",
                "name": "Demo organization", "state": "active", "owner_name": "Demo owner",
                "company": null, "updated_at": 1_790_000_123, "generation": 86
            }),
        }
    );
    assert_eq!(
        DocBuilder::version(
            VersionRow {
                app_tombstoned: true,
                ..version()
            },
            87
        )
        .unwrap(),
        DocumentChange::Delete {
            id: Uuid::from_u128(5)
        }
    );
    assert_eq!(
        DocBuilder::org(
            OrgRow {
                state: "tombstoned".into(),
                ..org()
            },
            88
        )
        .unwrap(),
        DocumentChange::Delete {
            id: Uuid::from_u128(3)
        }
    );
}
