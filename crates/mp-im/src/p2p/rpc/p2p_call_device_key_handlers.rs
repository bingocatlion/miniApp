//! Wire2 RPCs for the durable call device key directory.

use std::{sync::Arc, time::Duration};

use im_protocol::{
    protocol::{ApiMethodId, P2pCallGetDeviceKeyRequest, P2pCallPublishDeviceKeyRequest},
    rpc_context::RpcContext,
    server::rpc::{RpcHandler, RpcServer},
    wire2::control::error_code,
    ProtocolError, ProtocolResult,
};
use mp_kernel::clock::Clock;
use prost::Message;

use crate::{
    envelope::rpc::PgPool, p2p::peer_certificate::postgres::PostgresPeerRegistrationAuthority,
};

use super::p2p_peer_handlers::{block_on_peer, decode_request};

struct CallDeviceKeyHandler {
    id: ApiMethodId,
    authority: Arc<PostgresPeerRegistrationAuthority>,
}

impl RpcHandler for CallDeviceKeyHandler {
    /// Dispatches only to the authenticated publication or exact device lookup.
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        match self.id {
            ApiMethodId::ApiP2pCallpublishdevicekey => {
                let request = decode_request::<P2pCallPublishDeviceKeyRequest>(params)?;
                let key = request.key.ok_or_else(|| ProtocolError::RpcError {
                    code: error_code::VALIDATION_FAILED,
                    message: "A signed call device key is required".into(),
                })?;
                let response = block_on_peer(self.authority.publish_call_device_key(context, key))?;
                Ok(response.encode_to_vec())
            }
            ApiMethodId::ApiP2pCallgetdevicekey => {
                let request = decode_request::<P2pCallGetDeviceKeyRequest>(params)?;
                let response = block_on_peer(self.authority.get_call_device_key(context, request))?;
                Ok(response.encode_to_vec())
            }
            other => Err(ProtocolError::InvalidConstructorId(other as i32)),
        }
    }

    fn method_id(&self) -> i32 {
        self.id as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Installs the PostgreSQL-backed key RPCs on the independent Wire2 gateway.
pub fn register_postgres_call_device_key_handlers(
    rpc: &mut RpcServer,
    pool: PgPool,
    clock: Arc<dyn Clock>,
) {
    let authority = Arc::new(PostgresPeerRegistrationAuthority::new(pool, clock));
    for id in [
        ApiMethodId::ApiP2pCallpublishdevicekey,
        ApiMethodId::ApiP2pCallgetdevicekey,
    ] {
        rpc.register_handler(Box::new(CallDeviceKeyHandler {
            id,
            authority: authority.clone(),
        }));
    }
}
