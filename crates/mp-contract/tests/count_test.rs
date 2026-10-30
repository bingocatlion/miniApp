//! f1 task 4.1: generated tables match docs/contracts/catalog.json independently of the generator.
use mp_contract::{ALL_METHOD_IDS, CONTRACT_HASH, ROUTED_METHODS};

fn catalog() -> serde_json::Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/contracts/catalog.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).expect("catalog.json")).expect("valid json")
}

#[test]
fn should_have_one_method_spec_per_method_and_surface_when_generated() {
    let doc = catalog();
    let methods = doc["methods"].as_array().unwrap();
    let routed: usize = methods
        .iter()
        .map(|m| m["routes"].as_array().unwrap().len())
        .sum();
    assert_eq!(ROUTED_METHODS.len(), routed);
    assert_eq!(ALL_METHOD_IDS.len(), methods.len());
    assert_eq!(ALL_METHOD_IDS.len(), 262);
}

#[test]
fn should_embed_the_catalog_contract_hash() {
    assert_eq!(CONTRACT_HASH, catalog()["contract_hash"].as_str().unwrap());
}

#[test]
fn should_roundtrip_typed_dto_with_optional_fields() {
    let req = mp_contract::AuthLoginRequest {
        username: "u".into(),
        password: "p".into(),
        captcha: None,
        totp: Some("123456".into()),
    };
    let json = serde_json::to_value(&req).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"username": "u", "password": "p", "totp": "123456"})
    );
    assert_eq!(
        serde_json::from_value::<mp_contract::AuthLoginRequest>(json).unwrap(),
        req
    );
}

#[test]
fn should_expose_permission_codes_equal_to_method_ids() {
    assert_eq!(
        mp_contract::perm::TENANT_REVIEWS_DECIDE,
        "tenant.reviews.decide"
    );
}
