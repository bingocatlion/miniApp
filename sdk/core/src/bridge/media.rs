//! Native media handlers for the mini-program bridge.

use std::sync::Arc;

use serde_json::Value;
use uuid::Uuid;

use super::{AuthorizedBridgeCall, BridgeError, Rejection};
use crate::{app_session::CompressImageOptions, MpSdk, SdkError};

/// Encodes a local application image through the same facade as a trusted native host.
pub(super) async fn compress_image(
    sdk: &Arc<MpSdk>,
    call: AuthorizedBridgeCall,
) -> Result<Value, BridgeError> {
    let id = Some(call.request_id);
    let session = sdk
        .bound_bridge_session(&call.policy.namespace, call.ticket)
        .map_err(|error| BridgeError::from_sdk(error, id))?;
    let options: CompressImageOptions = serde_json::from_value(Value::Object(call.parameters))
        .map_err(|_| BridgeError::new(Rejection::InvalidField("options"), id))?;
    let media = session.media().map_err(|error| media_failure(error, id))?;
    let encoded = media
        .compress_image(options)
        .await
        .map_err(|error| media_failure(error, id))?;
    serde_json::to_value(encoded).map_err(|_| BridgeError::new(Rejection::Unavailable, id))
}

/// Maps media errors to fixed bridge diagnostics without exposing the source or local filesystem.
fn media_failure(error: SdkError, id: Option<Uuid>) -> BridgeError {
    let rejection = match error.record().code {
        1001 => Rejection::InvalidField("options"),
        1103 => Rejection::InvalidVirtualPath,
        1304 => Rejection::MediaLimitExceeded,
        1600 => Rejection::FileNotFound,
        3004 => Rejection::CapabilityNotDeclared("media"),
        9012 => Rejection::SurfaceDisabled("path_resolver_unavailable"),
        9016 => Rejection::MediaUnsupported,
        code => return BridgeError::from_sdk_code(code, id),
    };
    BridgeError::new(rejection, id)
}
