use async_trait::async_trait;
use im_protocol::protocol::P2pDiscoveryAdvertisement;

use crate::errors::{Result as SdkResult, SdkError};

use super::{P2pDiscoveryBackend, P2pDiscoveryBackendEvent};

/// WASM discovery backend that explicitly reports LAN discovery as unsupported.
#[derive(Debug, Clone, Default)]
pub struct WasmNoopP2pDiscoveryBackend;

#[async_trait(?Send)]
impl P2pDiscoveryBackend for WasmNoopP2pDiscoveryBackend {
    async fn start_advertise(&self, _advertisement: P2pDiscoveryAdvertisement) -> SdkResult<()> {
        Err(SdkError::InvalidInput(
            "LAN discovery is not supported on WASM; use explicit ticket or relay".to_string(),
        ))
    }

    async fn start_browse(&self) -> SdkResult<()> {
        Err(SdkError::InvalidInput(
            "LAN discovery is not supported on WASM; use explicit ticket or relay".to_string(),
        ))
    }

    async fn stop(&self) -> SdkResult<()> {
        Ok(())
    }

    async fn poll_events(&self) -> SdkResult<Vec<P2pDiscoveryBackendEvent>> {
        Ok(Vec::new())
    }
}
