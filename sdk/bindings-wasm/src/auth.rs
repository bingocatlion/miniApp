//! Authentication WASM bindings

use js_sys::Promise;
use serde_json::Value as JsonValue;
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;

use crate::error::SdkError;

#[derive(Debug, Default, Clone)]
pub(crate) struct AuthState {
    pub token: Option<String>,
    pub refresh_token: Option<String>,
    pub authenticated: bool,
}

/// Authentication Manager for WASM
#[wasm_bindgen]
pub struct AuthManager {
    api_endpoint: String,
    state: Rc<RefCell<AuthState>>,
    http_client: reqwest::Client,
}

fn normalize_endpoint(api_endpoint: &str) -> String {
    api_endpoint.trim_end_matches('/').to_string()
}

fn extract_error_message(body: &JsonValue, fallback: impl Into<String>) -> String {
    body.get("message")
        .and_then(|value| value.as_str())
        .or_else(|| body.get("error").and_then(|value| value.as_str()))
        .map(|value| value.to_string())
        .unwrap_or_else(|| fallback.into())
}

fn extract_tokens(body: &JsonValue) -> Result<(String, Option<String>), JsValue> {
    let payload = body.get("data").unwrap_or(body);
    let access_token = payload
        .get("accessToken")
        .or_else(|| payload.get("access_token"))
        .or_else(|| payload.get("token"))
        .and_then(|value| value.as_str())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            serde_wasm_bindgen::to_value(&SdkError::new(
                "SerializationError".to_string(),
                "Auth response missing access token".to_string(),
            ))
            .unwrap_or(JsValue::NULL)
        })?;

    let refresh_token = payload
        .get("refreshToken")
        .or_else(|| payload.get("refresh_token"))
        .and_then(|value| value.as_str())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());

    Ok((access_token, refresh_token))
}

#[wasm_bindgen]
impl AuthManager {
    /// Create a new authentication manager
    #[wasm_bindgen(constructor)]
    pub fn new(api_endpoint: String) -> Self {
        Self {
            api_endpoint,
            state: Rc::new(RefCell::new(AuthState::default())),
            http_client: reqwest::Client::new(),
        }
    }

    /// Login with username and password
    #[wasm_bindgen]
    pub fn login(&mut self, username: String, password: String) -> Promise {
        let endpoint = normalize_endpoint(&self.api_endpoint);
        let http_client = self.http_client.clone();
        let state = Rc::clone(&self.state);
        wasm_bindgen_futures::future_to_promise(async move {
            let normalized_username = username.trim().to_string();
            let normalized_password = password.trim().to_string();
            if normalized_username.is_empty() || normalized_password.is_empty() {
                return Err(serde_wasm_bindgen::to_value(&SdkError::new(
                    "AuthenticationError".to_string(),
                    "Username and password are required".to_string(),
                ))
                .unwrap_or(JsValue::NULL));
            }

            let response = http_client
                .post(format!("{}/api/v1/auth/login", endpoint))
                .json(&serde_json::json!({
                    "username": normalized_username,
                    "password": normalized_password,
                }))
                .send()
                .await
                .map_err(|error| {
                    serde_wasm_bindgen::to_value(&SdkError::new(
                        "NetworkError".to_string(),
                        format!("Login request failed: {}", error),
                    ))
                    .unwrap_or(JsValue::NULL)
                })?;

            let status = response.status();
            let body = response.json::<JsonValue>().await.map_err(|error| {
                serde_wasm_bindgen::to_value(&SdkError::new(
                    "SerializationError".to_string(),
                    format!("Invalid login response payload: {}", error),
                ))
                .unwrap_or(JsValue::NULL)
            })?;

            if !status.is_success() {
                return Err(serde_wasm_bindgen::to_value(&SdkError::new(
                    "AuthenticationError".to_string(),
                    extract_error_message(
                        &body,
                        format!("Login failed with status {}", status.as_u16()),
                    ),
                ))
                .unwrap_or(JsValue::NULL));
            }

            if body
                .get("code")
                .and_then(|value| value.as_i64())
                .unwrap_or(0)
                != 0
            {
                return Err(serde_wasm_bindgen::to_value(&SdkError::new(
                    "AuthenticationError".to_string(),
                    extract_error_message(&body, "Login failed"),
                ))
                .unwrap_or(JsValue::NULL));
            }

            let (access_token, refresh_token) = extract_tokens(&body)?;

            let mut auth = state.borrow_mut();
            auth.token = Some(access_token);
            auth.refresh_token = refresh_token;
            auth.authenticated = true;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Logout the current user
    #[wasm_bindgen]
    pub fn logout(&mut self) -> Promise {
        let endpoint = normalize_endpoint(&self.api_endpoint);
        let http_client = self.http_client.clone();
        let access_token = self.state.borrow().token.clone();
        let state = Rc::clone(&self.state);

        wasm_bindgen_futures::future_to_promise(async move {
            let access_token = access_token.ok_or_else(|| {
                serde_wasm_bindgen::to_value(&SdkError::new(
                    "AuthenticationError".to_string(),
                    "Not authenticated".to_string(),
                ))
                .unwrap_or(JsValue::NULL)
            })?;

            let response = http_client
                .post(format!("{}/api/v1/auth/logout", endpoint))
                .header("Authorization", format!("Bearer {}", access_token))
                .send()
                .await
                .map_err(|error| {
                    serde_wasm_bindgen::to_value(&SdkError::new(
                        "NetworkError".to_string(),
                        format!("Logout request failed: {}", error),
                    ))
                    .unwrap_or(JsValue::NULL)
                })?;

            let status = response.status();
            let body = response.json::<JsonValue>().await.map_err(|error| {
                serde_wasm_bindgen::to_value(&SdkError::new(
                    "SerializationError".to_string(),
                    format!("Invalid logout response payload: {}", error),
                ))
                .unwrap_or(JsValue::NULL)
            })?;

            if !status.is_success() {
                let kind = if status.as_u16() == 503 {
                    "ServiceUnavailable"
                } else {
                    "AuthenticationError"
                };
                return Err(serde_wasm_bindgen::to_value(&SdkError::new(
                    kind.to_string(),
                    extract_error_message(
                        &body,
                        format!("Logout failed with status {}", status.as_u16()),
                    ),
                ))
                .unwrap_or(JsValue::NULL));
            }

            if body
                .get("code")
                .and_then(|value| value.as_i64())
                .unwrap_or(0)
                != 0
            {
                return Err(serde_wasm_bindgen::to_value(&SdkError::new(
                    "AuthenticationError".to_string(),
                    extract_error_message(&body, "Logout failed"),
                ))
                .unwrap_or(JsValue::NULL));
            }

            let mut auth = state.borrow_mut();
            auth.token = None;
            auth.refresh_token = None;
            auth.authenticated = false;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Set bearer token directly.
    #[wasm_bindgen]
    pub fn set_token(&mut self, token: String) {
        let normalized = token.trim().to_string();
        let mut auth = self.state.borrow_mut();
        if normalized.is_empty() {
            auth.token = None;
            auth.refresh_token = None;
            auth.authenticated = false;
        } else {
            auth.token = Some(normalized);
            auth.authenticated = true;
        }
    }

    /// Get the current authentication token
    #[wasm_bindgen]
    pub fn get_token(&self) -> Promise {
        let token = self.state.borrow().token.clone();

        wasm_bindgen_futures::future_to_promise(async move {
            match token {
                Some(token) => Ok(JsValue::from_str(&token)),
                None => Ok(JsValue::NULL),
            }
        })
    }

    /// Check if the user is authenticated
    #[wasm_bindgen]
    pub fn is_authenticated(&self) -> Promise {
        let is_auth = self.state.borrow().authenticated;

        wasm_bindgen_futures::future_to_promise(async move { Ok(JsValue::from_bool(is_auth)) })
    }

    /// Refresh the authentication token
    #[wasm_bindgen]
    pub fn refresh_token(&mut self) -> Promise {
        let endpoint = normalize_endpoint(&self.api_endpoint);
        let http_client = self.http_client.clone();
        let (is_authenticated, refresh_token, access_token) = {
            let auth = self.state.borrow();
            (
                auth.authenticated,
                auth.refresh_token.clone(),
                auth.token.clone(),
            )
        };
        let state = Rc::clone(&self.state);
        wasm_bindgen_futures::future_to_promise(async move {
            if !is_authenticated {
                return Err(serde_wasm_bindgen::to_value(&SdkError::new(
                    "AuthenticationError".to_string(),
                    "Not authenticated".to_string(),
                ))
                .unwrap_or(JsValue::NULL));
            }

            let refresh_payload = refresh_token.or(access_token).ok_or_else(|| {
                serde_wasm_bindgen::to_value(&SdkError::new(
                    "AuthenticationError".to_string(),
                    "No refresh token available".to_string(),
                ))
                .unwrap_or(JsValue::NULL)
            })?;

            let response = http_client
                .post(format!("{}/api/v1/auth/refresh", endpoint))
                .json(&serde_json::json!({
                    "refresh_token": refresh_payload,
                }))
                .send()
                .await
                .map_err(|error| {
                    serde_wasm_bindgen::to_value(&SdkError::new(
                        "NetworkError".to_string(),
                        format!("Refresh request failed: {}", error),
                    ))
                    .unwrap_or(JsValue::NULL)
                })?;

            let status = response.status();
            let body = response.json::<JsonValue>().await.map_err(|error| {
                serde_wasm_bindgen::to_value(&SdkError::new(
                    "SerializationError".to_string(),
                    format!("Invalid refresh response payload: {}", error),
                ))
                .unwrap_or(JsValue::NULL)
            })?;

            if !status.is_success() {
                return Err(serde_wasm_bindgen::to_value(&SdkError::new(
                    "AuthenticationError".to_string(),
                    extract_error_message(
                        &body,
                        format!("Refresh failed with status {}", status.as_u16()),
                    ),
                ))
                .unwrap_or(JsValue::NULL));
            }

            if body
                .get("code")
                .and_then(|value| value.as_i64())
                .unwrap_or(0)
                != 0
            {
                return Err(serde_wasm_bindgen::to_value(&SdkError::new(
                    "AuthenticationError".to_string(),
                    extract_error_message(&body, "Refresh token failed"),
                ))
                .unwrap_or(JsValue::NULL));
            }

            let (new_access_token, new_refresh_token) = extract_tokens(&body)?;
            let mut auth = state.borrow_mut();
            auth.token = Some(new_access_token);
            if new_refresh_token.is_some() {
                auth.refresh_token = new_refresh_token;
            }
            auth.authenticated = true;
            Ok(JsValue::UNDEFINED)
        })
    }
}

impl AuthManager {
    pub(crate) fn shared_state(&self) -> Rc<RefCell<AuthState>> {
        Rc::clone(&self.state)
    }

    pub(crate) fn duplicate(&self) -> Self {
        Self {
            api_endpoint: self.api_endpoint.clone(),
            state: Rc::clone(&self.state),
            http_client: self.http_client.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    fn test_auth_manager_creation() {
        let auth = AuthManager::new("https://api.example.com".to_string());
        assert_eq!(auth.api_endpoint, "https://api.example.com");
        assert!(!auth.state.borrow().authenticated);
    }
}
