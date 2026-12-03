//! HTTP-only browser binding for one compiled console namespace.

use mp_contract::{MethodSpec, Surface, Transport};
use mp_sdk_core::management::{ManagementError, ManagementPipeline, PipelineConfig};
use serde::Serialize;
use serde_json::json;
use wasm_bindgen::prelude::*;
use web_sys::{RequestInit, Response};

#[cfg(any(
    feature = "host",
    feature = "im",
    all(feature = "console-dev", feature = "console-tenant"),
    all(feature = "console-dev", feature = "console-ops"),
    all(feature = "console-tenant", feature = "console-ops"),
))]
compile_error!("build exactly one console feature without host or im");

#[cfg(feature = "console-dev")]
#[path = "console_generated/dev.rs"]
mod dev;
#[cfg(feature = "console-ops")]
#[path = "console_generated/ops.rs"]
mod ops;
#[cfg(feature = "console-tenant")]
#[path = "console_generated/tenant.rs"]
mod tenant;

#[cfg(feature = "console-dev")]
use dev::browser_route;
#[cfg(feature = "console-ops")]
use ops::browser_route;
#[cfg(feature = "console-tenant")]
use tenant::browser_route;

const CONSOLE_SURFACE: Surface = if cfg!(feature = "console-dev") {
    Surface::Dev
} else if cfg!(feature = "console-tenant") {
    Surface::Tenant
} else {
    Surface::Admin
};

/// Owns one console session and a separate anonymous transport to the same origin.
#[wasm_bindgen]
pub struct ManagementClient {
    management: ManagementPipeline,
    public: ManagementPipeline,
}

#[wasm_bindgen]
impl ManagementClient {
    /// Initializes an isolated console instance without making a request.
    #[wasm_bindgen(constructor)]
    pub fn new(base_url: String, locale: Option<String>) -> Result<ManagementClient, JsValue> {
        let config = PipelineConfig {
            base_url,
            accept_language: locale,
        };
        let management = ManagementPipeline::for_origin(config.clone()).map_err(failure)?;
        let public = ManagementPipeline::new(config);
        Ok(Self { management, public })
    }

    /// Installs the current console's bearer and refresh credentials.
    #[wasm_bindgen(js_name = setCredentials)]
    pub fn set_credentials(
        &self,
        access_token: String,
        refresh_token: String,
    ) -> Result<(), JsValue> {
        self.management
            .set_credentials(CONSOLE_SURFACE, access_token, refresh_token)
            .map_err(failure)
    }

    /// Releases the current instance's credentials and any pending refresh.
    #[wasm_bindgen(js_name = clearCredentials)]
    pub fn clear_credentials(&self) {
        self.management.set_access_token(None);
    }

    /// Selects the default tenant scope for ops requests.
    #[cfg(feature = "console-ops")]
    #[wasm_bindgen(js_name = setTenant)]
    pub fn set_tenant(&self, tenant_id: Option<String>) {
        self.management.set_tenant_id(tenant_id);
    }

    /// Exchanges a prepared browser request using the method ID of a generated catalog operation.
    #[wasm_bindgen(js_name = exchangeBrowser)]
    pub async fn exchange_browser(
        &self,
        method_id: &str,
        args: Box<[String]>,
        options: RequestInit,
        query: Option<String>,
    ) -> Result<Response, JsValue> {
        let route = browser_route(method_id)
            .ok_or_else(|| JsValue::from_str("console method unavailable"))?;
        self.management
            .exchange_browser(route, &args, options, query.as_deref())
            .await
    }
}

impl ManagementClient {
    /// Dispatches one generated operation through the typed core transport.
    async fn invoke<M: MethodSpec>(
        &self,
        args: &[&str],
        body: JsValue,
    ) -> Result<JsValue, JsValue> {
        let body = serde_wasm_bindgen::from_value(body)
            .map_err(|_| failure(ManagementError::InvalidInput("invalid request body".into())))?;
        let transport = if M::SURFACE == Surface::Public {
            &self.public
        } else {
            &self.management
        };
        let result = transport.call::<M>(args, body).await.map_err(failure)?;
        result
            .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
            .map_err(|_| {
                failure(ManagementError::InvalidResponse(
                    "invalid response body".into(),
                ))
            })
    }
}

/// Encodes a stable JS rejection without including raw transport diagnostics.
fn failure(error: ManagementError) -> JsValue {
    let value = match error {
        ManagementError::Api {
            code,
            error_key,
            message,
            details,
            request_id,
        } => {
            json!({ "code": code, "error_key": error_key, "message": message,
                "details": details, "request_id": request_id })
        }
        ManagementError::InvalidInput(message) => {
            json!({ "code": 1001, "error_key": "error.params.invalid", "message": message })
        }
        ManagementError::Network(_) => {
            json!({ "code": 9001, "error_key": "sdk.network_unreachable", "message": "console unavailable" })
        }
        ManagementError::InvalidResponse(_) => {
            json!({ "code": 1000, "error_key": "error.general", "message": "invalid console response" })
        }
    };
    value
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .unwrap_or_else(|_| JsValue::from_str("invalid console response"))
}
