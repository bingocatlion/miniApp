//! Compatibility entry point for the shared signed Wire2 key set.

use actix_web::{get, web, HttpRequest, HttpResponse};
use mp_im::protocol::websocket::keyset::serve_current_key_set;
use std::sync::Arc;

pub use mp_im::protocol::websocket::keyset::{
    key_set_response, resolve_key_set_document, KeySetDocument, KeySetUnavailable,
    DEV_ROOT_SEED_ENV, KEYSET_MAX_AGE_SECS, SIGNED_KEYSET_ENV,
};

/// Serves the protocol server's current signed Wire2 keys on the existing platform route.
#[get("/v2/wire/keyset")]
pub async fn wire2_keyset(
    request: HttpRequest,
    messaging: web::Data<Arc<crate::messaging::integration::IntegratedMessagingService>>,
) -> HttpResponse {
    let server = messaging.protocol_server().message_server().read().await;
    serve_current_key_set(&request, server.key_manager(), None)
}
