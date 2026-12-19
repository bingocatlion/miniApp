//! Binds the SDK application's credential vault to the native secure-storage port.

use std::sync::Arc;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use mp_sdk_core::{
    credential_store::{SecureCredentialStore, APP_REFRESH_RECORD_KEY},
    SdkError, SdkResult,
};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use zeroize::{Zeroize, Zeroizing};

use crate::{
    ports::{
        HostPorts, PORT_SECURE_STORAGE_DELETE, PORT_SECURE_STORAGE_GET, PORT_SECURE_STORAGE_PUT,
    },
    threading::mark_current_thread_as_blocking_pool,
};

pub(super) struct PortCredentialStore {
    ports: Arc<dyn HostPorts>,
    turn: Arc<Mutex<()>>,
}

#[derive(Serialize)]
struct Request<'a> {
    ns: &'a str,
    key: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    value_b64: Option<&'a str>,
}

impl PortCredentialStore {
    /// Creates a credential adapter without invoking host code during foundation setup.
    pub(super) fn new(ports: Arc<dyn HostPorts>) -> Self {
        Self {
            ports,
            turn: Arc::new(Mutex::new(())),
        }
    }

    /// Preserves operation order even when an SDK request stops waiting for its host IO.
    async fn call(
        &self,
        port: &'static str,
        namespace: &str,
        value: Option<&[u8]>,
    ) -> SdkResult<Option<Zeroizing<String>>> {
        let value = value.map(|bytes| Zeroizing::new(STANDARD.encode(bytes)));
        let body = Zeroizing::new(
            serde_json::to_string(&Request {
                ns: namespace,
                key: APP_REFRESH_RECORD_KEY,
                value_b64: value.as_ref().map(|value| value.as_str()),
            })
            .map_err(|_| storage_error())?,
        );
        let turn = self.turn.clone().lock_owned().await;
        let ports = self.ports.clone();
        tokio::task::spawn_blocking(move || {
            let _turn = turn;
            mark_current_thread_as_blocking_pool();
            ports
                .call(port, &body)
                .map(|response| response.map(Zeroizing::new))
                .map_err(|error| {
                    tracing::debug!(port, code = error.code, "secure credential port failed");
                    storage_error()
                })
        })
        .await
        .map_err(|_| storage_error())?
    }
}

#[async_trait::async_trait]
impl SecureCredentialStore for PortCredentialStore {
    /// Decodes the bytes returned from the existing platform secure-storage contract.
    async fn get(&self, namespace: &str) -> SdkResult<Option<Zeroizing<Vec<u8>>>> {
        #[derive(Deserialize, Zeroize, zeroize::ZeroizeOnDrop)]
        struct Record {
            value_b64: String,
        }
        self.call(PORT_SECURE_STORAGE_GET, namespace, None)
            .await?
            .map(|value| {
                let record: Record = serde_json::from_str(&value).map_err(|_| storage_error())?;
                STANDARD
                    .decode(&record.value_b64)
                    .map(Zeroizing::new)
                    .map_err(|_| storage_error())
            })
            .transpose()
    }

    /// Replaces one record through the host's durable secure-storage implementation.
    async fn put(&self, namespace: &str, value: &[u8]) -> SdkResult<()> {
        self.call(PORT_SECURE_STORAGE_PUT, namespace, Some(value))
            .await
            .map(drop)
    }

    /// Clears one record through the host's secure-storage implementation.
    async fn delete(&self, namespace: &str) -> SdkResult<()> {
        self.call(PORT_SECURE_STORAGE_DELETE, namespace, None)
            .await
            .map(drop)
    }
}

/// Keeps provider failure details and credential payloads out of host error bodies.
fn storage_error() -> SdkError {
    SdkError::StorageError("platform secure credential storage unavailable".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::FfiError;
    use serde_json::{json, Value};
    use std::sync::Mutex as BlockingMutex;

    #[derive(Default)]
    struct MemoryPort(BlockingMutex<Option<String>>);

    impl HostPorts for MemoryPort {
        fn call(&self, port: &str, body: &str) -> Result<Option<String>, FfiError> {
            let body: Value = serde_json::from_str(body).unwrap();
            assert_eq!(body["ns"], "sdk-profile");
            assert_eq!(body["key"], APP_REFRESH_RECORD_KEY);
            let mut record = self.0.lock().unwrap();
            match port {
                PORT_SECURE_STORAGE_GET => Ok(record
                    .as_ref()
                    .map(|value| json!({ "value_b64": value }).to_string())),
                PORT_SECURE_STORAGE_PUT => {
                    *record = Some(body["value_b64"].as_str().unwrap().into());
                    Ok(None)
                }
                PORT_SECURE_STORAGE_DELETE => {
                    *record = None;
                    Ok(None)
                }
                _ => Err(FfiError::invalid_params(&["port"])),
            }
        }
    }

    #[tokio::test]
    async fn should_round_trip_exact_credential_bytes_and_reject_a_malformed_record() {
        // given
        let host = Arc::new(MemoryPort::default());
        let port = PortCredentialStore::new(host.clone());
        let bytes = [0xf8, 0xff];
        assert!(port.get("sdk-profile").await.unwrap().is_none());

        // when
        port.put("sdk-profile", &bytes).await.unwrap();

        // then
        assert_eq!(host.0.lock().unwrap().as_deref(), Some("+P8="));
        assert_eq!(
            &**port.get("sdk-profile").await.unwrap().as_ref().unwrap(),
            &bytes
        );
        *host.0.lock().unwrap() = Some("malformed!".into());
        assert!(matches!(
            port.get("sdk-profile").await,
            Err(mp_sdk_core::SdkError {
                diagnostic: mp_sdk_core::SdkErrorKind::StorageError(_),
                ..
            })
        ));
        port.delete("sdk-profile").await.unwrap();
        assert!(port.get("sdk-profile").await.unwrap().is_none());
    }
}
