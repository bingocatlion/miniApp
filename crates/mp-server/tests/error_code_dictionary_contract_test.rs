//! CT for f2 task 5.1: `ErrorCode` equals `docs/contracts/error-codes.json` entry by entry.

use mp_server::errors::ErrorCode;
use serde_json::Value;
use std::collections::BTreeMap;

/// Loads the generated dictionary from the repository root.
fn dictionary() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/contracts/error-codes.json"
    );
    let raw = std::fs::read_to_string(path).expect("read error-codes.json");
    serde_json::from_str(&raw).expect("parse error-codes.json")
}

/// (http, i18n_key, retryable) per code, the way the dictionary states it.
type Row = (u16, String, bool);

fn expected_rows(dict: &Value) -> BTreeMap<i32, Row> {
    let mut rows = BTreeMap::new();
    for entry in dict["codes"].as_array().expect("codes array") {
        let code = entry["code"].as_i64().expect("code") as i32;
        if code == 0 {
            continue; // `Ok` is the success code, not an ErrorCode variant.
        }
        rows.insert(
            code,
            (
                entry["http"].as_u64().expect("http") as u16,
                entry["i18n_key"].as_str().expect("i18n_key").to_owned(),
                entry["retryable"].as_bool().expect("retryable"),
            ),
        );
    }
    rows
}

fn actual_rows() -> BTreeMap<i32, Row> {
    ErrorCode::ALL
        .iter()
        .map(|c| {
            (
                c.code(),
                (
                    c.http_status().as_u16(),
                    c.i18n_key().to_owned(),
                    c.retryable(),
                ),
            )
        })
        .collect()
}

#[test]
fn error_code_dictionary_contract_test() {
    let dict = dictionary();
    let expected = expected_rows(&dict);
    let mut actual = actual_rows();

    // Range entries (2000–2006, `validation.*`) are checked by range, then set aside.
    for range in dict["ranges"].as_array().expect("ranges array") {
        let from = range["from"].as_i64().unwrap() as i32;
        let to = range["to"].as_i64().unwrap() as i32;
        let http = range["http"].as_u64().unwrap() as u16;
        let retryable = range["retryable"].as_bool().unwrap();
        let prefix = range["i18n_key"].as_str().unwrap().trim_end_matches('*');
        for code in from..=to {
            let (h, key, r) = actual
                .remove(&code)
                .unwrap_or_else(|| panic!("range code {code} missing from ErrorCode"));
            assert_eq!(h, http, "code {code} http");
            assert_eq!(r, retryable, "code {code} retryable");
            assert!(
                key.starts_with(prefix),
                "code {code} key {key} not under {prefix}"
            );
        }
    }

    assert_eq!(
        actual, expected,
        "ErrorCode and error-codes.json differ (code -> (http, i18n_key, retryable))"
    );
}

#[test]
fn error_codes_exclude_client_reserved_range() {
    for code in ErrorCode::ALL {
        assert!(
            !(9000..=9199).contains(&code.code()),
            "{code:?} is in the SDK / host reserved range 9000–9199"
        );
    }
}
