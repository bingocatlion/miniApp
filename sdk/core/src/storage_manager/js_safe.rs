//! JS-number-safe identifiers and sentinels for browser (IndexedDB) storage.
//!
//! The im-protocol IndexedDB backend persists every record through
//! `serde_json` → `JSON.parse` → IndexedDB → `JSON.stringify` → `serde_json`.
//! Every integer therefore passes through a JS `number` (IEEE-754 double) and
//! only survives exactly when `|v| <= Number.MAX_SAFE_INTEGER` (2^53 - 1).
//! Object-store keys are built with `JsValue::from_f64(id as f64)` and have the
//! same limit.
//!
//! Before this module the WASM storage manager wrote `expires_at: i64::MAX`
//! and record ids near `i64::MIN`. Those values come back as
//! `9223372036854776000` / `-9223372036854776000`, which `serde_json` rejects
//! for `i64` ("invalid value: integer `9223372036854776000`, expected i64"),
//! so every persisted session payload and device info record became
//! unreadable. Everything here stays inside the JS-safe integer range.
//!
//! Native backends (redb) keep their historical ids and sentinels: they never
//! cross a JS number and must stay readable for existing databases.

#![cfg_attr(
    not(all(feature = "client-storage-indexeddb", target_arch = "wasm32")),
    allow(dead_code)
)]

use super::DeviceRecord;

/// `Number.MAX_SAFE_INTEGER` (2^53 - 1): the largest integer a JS number holds exactly.
pub(crate) const JS_MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// "Never expires" sentinel for browser records (replaces `i64::MAX`).
///
/// Interpreted as Unix seconds it is ~285 million years in the future, so any
/// `expires_at < now` cleanup still treats the record as live.
pub(crate) const JS_SAFE_NEVER_EXPIRES: i64 = JS_MAX_SAFE_INTEGER;

/// Device-record id reserved for the SDK client device info record in browser storage.
///
/// It is the most negative JS-safe integer; [`session_data_record_id`] never
/// produces it, so the two record kinds cannot collide.
pub(crate) const JS_SAFE_DEVICE_INFO_RECORD_ID: i64 = -JS_MAX_SAFE_INTEGER;

/// Number of distinct ids available to session-data records: `[-(2^53 - 2), -1]`.
const SESSION_ID_SPACE: u64 = (JS_MAX_SAFE_INTEGER as u64) - 1;

/// Returns `true` when `value` round-trips exactly through a JS number.
///
/// # Arguments
/// * `value` - the integer that will be stored through IndexedDB.
pub(crate) fn is_js_safe_integer(value: i64) -> bool {
    (-JS_MAX_SAFE_INTEGER..=JS_MAX_SAFE_INTEGER).contains(&value)
}

/// Folds an arbitrary 64-bit hash into the negative JS-safe range `[-(2^53 - 2), -1]`.
///
/// Negative ids keep synthetic SDK records apart from real (positive) device
/// and session ids that share the same IndexedDB object stores.
///
/// # Arguments
/// * `raw` - any 64-bit hash (for example a legacy record id).
pub(crate) fn fold_into_negative_js_safe(raw: i64) -> i64 {
    let folded = ((raw as u64) % SESSION_ID_SPACE) as i64;
    -(folded + 1)
}

/// JS-safe `session_keys` id for an SDK session-data key.
///
/// # Arguments
/// * `legacy_session_id` - the historical 64-bit id derived from the key.
pub(crate) fn session_key_id(legacy_session_id: i64) -> i64 {
    let id = fold_into_negative_js_safe(legacy_session_id);
    tracing::debug!(legacy_session_id, id, "js_safe::session_key_id");
    id
}

/// JS-safe `device_records` id for an SDK session-data payload.
///
/// # Arguments
/// * `legacy_record_id` - the historical 64-bit record id derived from the key.
pub(crate) fn session_data_record_id(legacy_record_id: i64) -> i64 {
    let id = fold_into_negative_js_safe(legacy_record_id);
    tracing::debug!(legacy_record_id, id, "js_safe::session_data_record_id");
    id
}

/// Builds the browser `DeviceRecord` that stores an encoded session-data payload.
///
/// # Arguments
/// * `record_id` - id from [`session_data_record_id`].
/// * `encoded_payload` - payload already encoded as a JSON string.
/// * `created_at` - Unix seconds.
pub(crate) fn session_data_record(
    record_id: i64,
    encoded_payload: String,
    created_at: i64,
) -> DeviceRecord {
    DeviceRecord {
        device_id: record_id,
        symmetric_key: Vec::new(),
        device_info: Some(encoded_payload),
        created_at,
        expires_at: JS_SAFE_NEVER_EXPIRES,
    }
}

/// Returns `true` when every integer field of `record` survives a JS number round trip.
///
/// # Arguments
/// * `record` - the record about to be written to IndexedDB.
pub(crate) fn record_is_js_safe(record: &DeviceRecord) -> bool {
    is_js_safe_integer(record.device_id)
        && is_js_safe_integer(record.created_at)
        && is_js_safe_integer(record.expires_at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::DeserializeOwned;
    use serde::Serialize;
    use serde_json::Value;

    /// Re-encodes every JSON number the way `JSON.parse` + `JSON.stringify` would:
    /// through an IEEE-754 double, printed with the shortest round-trip digits.
    fn js_number_roundtrip_value(value: Value) -> Value {
        match value {
            Value::Number(number) => {
                let as_double = number.as_f64().expect("json number");
                let printed = if as_double.fract() == 0.0 && as_double.abs() < 1e21 {
                    // JS prints integral doubles below 1e21 without exponent.
                    format!("{}", as_double)
                } else {
                    format!("{:?}", as_double)
                };
                serde_json::from_str::<Value>(&printed).expect("re-parse js number")
            }
            Value::Array(items) => {
                Value::Array(items.into_iter().map(js_number_roundtrip_value).collect())
            }
            Value::Object(map) => Value::Object(
                map.into_iter()
                    .map(|(key, item)| (key, js_number_roundtrip_value(item)))
                    .collect(),
            ),
            other => other,
        }
    }

    /// Simulates the IndexedDB write/read path of im-protocol for `value`.
    fn simulate_indexeddb_roundtrip<T: Serialize + DeserializeOwned>(
        value: &T,
    ) -> Result<T, serde_json::Error> {
        let written = serde_json::to_value(value)?;
        let read_back = js_number_roundtrip_value(written).to_string();
        serde_json::from_str(&read_back)
    }

    #[test]
    fn simulator_reproduces_the_legacy_i64_max_failure() {
        let legacy = DeviceRecord {
            device_id: 1,
            symmetric_key: Vec::new(),
            device_info: Some("[1]".to_string()),
            created_at: 1,
            expires_at: i64::MAX,
        };
        let error = simulate_indexeddb_roundtrip(&legacy).expect_err("i64::MAX must not survive");
        assert!(
            error.to_string().contains("9223372036854776000"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn session_data_record_survives_js_number_roundtrip() {
        for key in ["k1", "app:1001:kv:shared", "message_42", "", "ttl-key"] {
            let legacy_id = super::super::im::derive_session_data_record_id(key);
            let record = session_data_record(
                session_data_record_id(legacy_id),
                "[1,2,3,4]".to_string(),
                1_761_000_000,
            );
            let back = simulate_indexeddb_roundtrip(&record)
                .unwrap_or_else(|e| panic!("record for {key:?} must round trip: {e}"));
            assert_eq!(back.device_id, record.device_id, "key {key:?}");
            assert_eq!(back.expires_at, record.expires_at, "key {key:?}");
            assert_eq!(back.created_at, record.created_at, "key {key:?}");
            assert_eq!(back.device_info, record.device_info, "key {key:?}");
            assert!(record_is_js_safe(&record), "key {key:?}");
        }
    }

    #[test]
    fn session_key_with_never_expires_survives_js_number_roundtrip() {
        let key = super::super::SessionKey::new([9u8; 32], JS_SAFE_NEVER_EXPIRES);
        let back = simulate_indexeddb_roundtrip(&key).expect("session key round trip");
        assert_eq!(back.expires_at, JS_SAFE_NEVER_EXPIRES);
        assert_eq!(back.symmetric_key, [9u8; 32]);
    }

    #[test]
    fn device_info_record_id_is_js_safe_and_reserved() {
        assert!(is_js_safe_integer(JS_SAFE_DEVICE_INFO_RECORD_ID));
        // Exact as an f64 object-store key.
        assert_eq!(
            (JS_SAFE_DEVICE_INFO_RECORD_ID as f64) as i64,
            JS_SAFE_DEVICE_INFO_RECORD_ID
        );
        for raw in [
            i64::MIN,
            i64::MIN + 7,
            -1,
            0,
            1,
            i64::MAX,
            0x1234_5678_9abc_def0,
        ] {
            assert_ne!(session_data_record_id(raw), JS_SAFE_DEVICE_INFO_RECORD_ID);
        }
    }

    #[test]
    fn fold_into_negative_js_safe_covers_boundaries() {
        assert_eq!(fold_into_negative_js_safe(0), -1);
        assert_eq!(fold_into_negative_js_safe(SESSION_ID_SPACE as i64), -1);
        assert_eq!(
            fold_into_negative_js_safe(SESSION_ID_SPACE as i64 - 1),
            -(JS_MAX_SAFE_INTEGER - 1)
        );
        for raw in [i64::MIN, i64::MIN + 1, -1, 1, i64::MAX, 42, -42] {
            let folded = fold_into_negative_js_safe(raw);
            assert!(folded < 0, "raw {raw} -> {folded}");
            assert!(folded > -JS_MAX_SAFE_INTEGER, "raw {raw} -> {folded}");
            assert!(is_js_safe_integer(folded));
            assert_eq!((folded as f64) as i64, folded, "f64 key must be exact");
        }
    }

    #[test]
    fn fold_is_deterministic_and_distinguishes_nearby_keys() {
        let a = session_data_record_id(super::super::im::derive_session_data_record_id("k1"));
        let b = session_data_record_id(super::super::im::derive_session_data_record_id("k1"));
        let c = session_data_record_id(super::super::im::derive_session_data_record_id("k2"));
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(session_key_id(1), session_key_id(2));
    }

    #[test]
    fn is_js_safe_integer_boundaries() {
        assert!(is_js_safe_integer(JS_MAX_SAFE_INTEGER));
        assert!(is_js_safe_integer(-JS_MAX_SAFE_INTEGER));
        assert!(!is_js_safe_integer(JS_MAX_SAFE_INTEGER + 1));
        assert!(!is_js_safe_integer(-JS_MAX_SAFE_INTEGER - 1));
        assert!(!is_js_safe_integer(i64::MAX));
        assert!(!is_js_safe_integer(i64::MIN));
    }

    #[test]
    fn legacy_record_is_reported_unsafe() {
        let legacy = DeviceRecord {
            device_id: i64::MIN + 7,
            symmetric_key: Vec::new(),
            device_info: None,
            created_at: 0,
            expires_at: i64::MAX,
        };
        assert!(!record_is_js_safe(&legacy));
    }
}
