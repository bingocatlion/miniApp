//! Ticket-scoped developer requests through the host bridge.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue, CONTENT_TYPE},
    Method,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;
use url::Url;
use uuid::Uuid;

use super::{AuthorizedBridgeCall, BridgeError, Rejection};
use crate::{trusted_request::TrustedRequest, MpSdk};

const DEFAULT_TIMEOUT_MS: u64 = 60_000;

/// Tracks executing requests for a single bound launch ticket.
#[derive(Default)]
pub(crate) struct RequestTasks {
    active: Mutex<HashMap<Uuid, CancellationToken>>,
}

struct PendingRequest {
    tasks: Arc<RequestTasks>,
    id: Option<Uuid>,
    cancel: CancellationToken,
}

impl RequestTasks {
    /// Reserves an optional task ID for the lifetime of the executing request.
    fn start(self: &Arc<Self>, id: Option<Uuid>) -> Result<PendingRequest, Rejection> {
        let cancel = CancellationToken::new();
        if let Some(id) = id {
            let mut active = self.active.lock().map_err(|_| Rejection::Unavailable)?;
            match active.entry(id) {
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(cancel.clone());
                }
                std::collections::hash_map::Entry::Occupied(_) => {
                    return Err(Rejection::InvalidField("task_id"));
                }
            }
        }
        Ok(PendingRequest {
            tasks: self.clone(),
            id,
            cancel,
        })
    }

    /// Cancels the matching live request when this ticket owns the ID.
    fn abort(&self, id: Uuid) -> Result<(), Rejection> {
        let active = self.active.lock().map_err(|_| Rejection::Unavailable)?;
        if let Some(cancel) = active.get(&id) {
            cancel.cancel();
        }
        Ok(())
    }
}

impl Drop for PendingRequest {
    /// Clears the task when the request returns, times out or loses its launch.
    fn drop(&mut self) {
        if let Some(id) = self.id {
            if let Ok(mut active) = self.tasks.active.lock() {
                active.remove(&id);
            }
        }
    }
}

#[derive(Deserialize)]
enum DataType {
    #[serde(rename = "json")]
    Json,
    #[serde(rename = "text")]
    Text,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestInput {
    url: String,
    method: String,
    #[serde(default)]
    headers: HashMap<String, String>,
    data: Option<Value>,
    data_type: Option<DataType>,
    timeout_ms: Option<u64>,
    #[serde(default)]
    with_token: bool,
    task_id: Option<Uuid>,
}

impl RequestInput {
    /// Encodes the HTTP input without accepting authorization headers from the caller.
    fn prepare(&mut self) -> Result<TrustedRequest, Rejection> {
        let method = Method::from_bytes(self.method.as_bytes())
            .map_err(|_| Rejection::InvalidField("method"))?;
        let mut headers = HeaderMap::with_capacity(self.headers.len());
        for (name, value) in self.headers.drain() {
            let name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| Rejection::InvalidField("headers"))?;
            let value =
                HeaderValue::from_str(&value).map_err(|_| Rejection::InvalidField("headers"))?;
            headers.append(name, value);
        }
        let mut url = std::mem::take(&mut self.url);
        let body = match self.data.take() {
            None => None,
            Some(data) if method == Method::GET => {
                url = append_query(&url, data)?;
                None
            }
            Some(Value::String(text)) => Some(text.into_bytes()),
            Some(data) => {
                headers
                    .entry(CONTENT_TYPE)
                    .or_insert(HeaderValue::from_static("application/json"));
                Some(serde_json::to_vec(&data).map_err(|_| Rejection::InvalidField("data"))?)
            }
        };
        Ok(TrustedRequest {
            url,
            method,
            headers,
            body,
            timeout: Duration::from_millis(self.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS)),
        })
    }
}

/// Encodes GET data into the query without creating a body.
fn append_query(input: &str, data: Value) -> Result<String, Rejection> {
    let mut url = Url::parse(input).map_err(|_| Rejection::RequestDomain)?;
    match data {
        Value::String(query) => {
            url.query_pairs_mut()
                .extend_pairs(url::form_urlencoded::parse(query.as_bytes()));
        }
        Value::Object(fields) => {
            let mut query = url.query_pairs_mut();
            for (name, value) in fields {
                let value = match value {
                    Value::String(value) => value,
                    json => json.to_string(),
                };
                query.append_pair(&name, &value);
            }
        }
        _ => return Err(Rejection::InvalidField("data")),
    }
    Ok(url.into())
}

/// Applies the authorized app's domain, scope and transport policy.
pub(super) async fn invoke(
    sdk: &Arc<MpSdk>,
    call: AuthorizedBridgeCall,
) -> Result<Value, BridgeError> {
    let request_id = Some(call.request_id);
    let error = |reason| BridgeError::new(reason, request_id);
    let mut input: RequestInput = serde_json::from_value(Value::Object(call.parameters))
        .map_err(|_| error(Rejection::InvalidField("request")))?;
    let request = input.prepare().map_err(error)?;
    let (session, tasks) = sdk
        .bound_bridge_request(&call.policy.namespace, call.ticket)
        .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
    let pending = tasks.start(input.task_id).map_err(error)?;
    let scopes = input.with_token.then_some(["openid"]);
    let send = session.trusted_request(request, scopes.as_ref().map(|scopes| scopes.as_slice()));
    let response = tokio::select! {
        biased;
        () = pending.cancel.cancelled() => return Err(error(Rejection::RequestCancelled)),
        result = send => result.map_err(|cause| {
            if cause.error_code() == 1001 {
                error(Rejection::InvalidField("request"))
            } else {
                BridgeError::from_sdk(cause, request_id)
            }
        })?,
    };
    let headers: HashMap<_, _> = response
        .headers
        .keys()
        .map(|name| {
            let value = response
                .headers
                .get_all(name)
                .iter()
                .filter_map(|value| value.to_str().ok())
                .collect::<Vec<_>>()
                .join(", ");
            (name.as_str(), value)
        })
        .collect();
    let text = || Value::String(String::from_utf8_lossy(&response.body).into_owned());
    let data = match input.data_type {
        Some(DataType::Text) => text(),
        _ => serde_json::from_slice(&response.body).unwrap_or_else(|_| text()),
    };
    Ok(json!({"status_code": response.status_code, "headers": headers, "data": data}))
}

/// Stops a matching request from the same admitted container.
pub(super) fn abort(sdk: &Arc<MpSdk>, call: AuthorizedBridgeCall) -> Result<Value, BridgeError> {
    let request_id = Some(call.request_id);
    let error = |reason| BridgeError::new(reason, request_id);
    let task = call
        .parameters
        .get("task_id")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(|| error(Rejection::InvalidField("task_id")))?;
    let (_, tasks) = sdk
        .bound_bridge_request(&call.policy.namespace, call.ticket)
        .map_err(|cause| BridgeError::from_sdk(cause, request_id))?;
    tasks.abort(task).map_err(error)?;
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Preserves the existing query and encodes GET data without an HTTP body.
    #[test]
    fn should_append_get_data_without_replacing_the_query() {
        let mut input: RequestInput = serde_json::from_value(json!({
            "url": "https://api.example/path?existing=1",
            "method": "GET",
            "data": {"name": "one & two", "page": 2}
        }))
        .unwrap();
        let request = input.prepare().unwrap();
        assert_eq!(
            request.url,
            "https://api.example/path?existing=1&name=one+%26+two&page=2"
        );
        assert!(request.body.is_none());
        assert_eq!(request.timeout, Duration::from_secs(60));
    }

    /// Uses JSON for structured bodies and preserves explicitly supplied content types.
    #[test]
    fn should_encode_json_body_with_existing_content_type_and_timeout() {
        let mut input: RequestInput = serde_json::from_value(json!({
            "url": "https://api.example/path",
            "method": "POST",
            "headers": {"Content-Type": "application/vnd.example+json"},
            "data": {"enabled": true},
            "timeout_ms": 1250
        }))
        .unwrap();
        let request = input.prepare().unwrap();
        assert_eq!(
            request.headers[CONTENT_TYPE],
            "application/vnd.example+json"
        );
        assert_eq!(
            request.body.as_deref(),
            Some(b"{\"enabled\":true}".as_slice())
        );
        assert_eq!(request.timeout, Duration::from_millis(1250));
    }

    /// A ticket can cancel only its own live task, and completed IDs can be reused.
    #[test]
    fn should_scope_active_cancellation_to_the_current_ticket() {
        let first = Arc::new(RequestTasks::default());
        let second = Arc::new(RequestTasks::default());
        let id = Uuid::now_v7();
        let pending = first.start(Some(id)).unwrap();
        assert!(matches!(
            first.start(Some(id)),
            Err(Rejection::InvalidField("task_id"))
        ));
        let other = second.start(Some(id)).unwrap();
        first.abort(id).unwrap();
        assert!(pending.cancel.is_cancelled());
        assert!(!other.cancel.is_cancelled());
        drop(pending);
        assert!(!first.start(Some(id)).unwrap().cancel.is_cancelled());
    }
}
