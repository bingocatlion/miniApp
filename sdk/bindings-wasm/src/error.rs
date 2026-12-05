//! Error handling for WASM bindings

use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;

/// SDK Error for WASM
#[wasm_bindgen]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SdkError {
    kind: String,
    message: String,
}

#[wasm_bindgen]
impl SdkError {
    /// Create a new error
    #[wasm_bindgen(constructor)]
    pub fn new(kind: String, message: String) -> Self {
        Self { kind, message }
    }

    /// Get error kind
    #[wasm_bindgen(getter)]
    pub fn kind(&self) -> String {
        self.kind.clone()
    }

    /// Get error message
    #[wasm_bindgen(getter)]
    pub fn message(&self) -> String {
        self.message.clone()
    }

    /// Convert to string
    #[wasm_bindgen(js_name = toString)]
    pub fn to_string(&self) -> String {
        format!("{}: {}", self.kind, self.message)
    }
}

/// Convert core SDK error to a JavaScript-friendly error object.
///
/// The returned value is a `js_sys::Error` with additional structured fields:
/// `type`, `name`, `message`, `code`, and optional `apiCode`. Platform responses also retain the
/// full SDK error record.
#[cfg(feature = "im")]
pub fn sdk_error_to_js_value(error: mp_sdk_core::errors::SdkError) -> JsValue {
    use js_sys::{Error as JsError, Object, Reflect};

    let error_type = error.error_type().to_string();
    let error_code = error.legacy_im_error_code();
    let error_message = error.error_message();

    let js_error = JsError::new(&error_message);
    let js_value: JsValue = js_error.into();
    let js_object = Object::from(js_value.clone());

    let _ = Reflect::set(
        &js_object,
        &JsValue::from_str("type"),
        &JsValue::from_str(&error_type),
    );
    let _ = Reflect::set(
        &js_object,
        &JsValue::from_str("name"),
        &JsValue::from_str(&error_type),
    );
    let _ = Reflect::set(
        &js_object,
        &JsValue::from_str("message"),
        &JsValue::from_str(&error_message),
    );
    let _ = Reflect::set(
        &js_object,
        &JsValue::from_str("code"),
        &JsValue::from_f64(error_code as f64),
    );

    let api_code = match &error {
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::Api { code, .. },
            ..
        } => Some(*code),
        mp_sdk_core::SdkError {
            diagnostic: mp_sdk_core::SdkErrorKind::Platform,
            record: error,
            ..
        } => Some(error.code),
        _ => None,
    };
    if let Some(code) = api_code {
        let _ = Reflect::set(
            &js_object,
            &JsValue::from_str("apiCode"),
            &JsValue::from_f64(code as f64),
        );
    }
    if let mp_sdk_core::SdkError {
        diagnostic: mp_sdk_core::SdkErrorKind::Platform,
        record,
        ..
    } = &error
    {
        if let Ok(data) = js_sys::JSON::parse(&record.to_json()) {
            Object::assign(&js_object, &Object::from(data));
        }
    }

    js_value
}

/// Convert a result to a JS Promise result
#[cfg(feature = "im")]
pub fn to_js_result<T, E>(result: Result<T, E>) -> Result<T, JsValue>
where
    T: Into<JsValue>,
    E: std::fmt::Display,
{
    result.map_err(|e| {
        let sdk_error = SdkError::new("Error".to_string(), e.to_string());
        serde_wasm_bindgen::to_value(&sdk_error).unwrap_or(JsValue::NULL)
    })
}
