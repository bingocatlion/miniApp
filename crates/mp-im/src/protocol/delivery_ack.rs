//! Compatibility device acknowledgement handlers shared by IM hosts.

use std::sync::Arc;
use std::time::Duration;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    ApiMethodId, MessagesMsgsAckRequest, MessagesMsgsAckResponse, MessagesReceivedQueueRequest,
    MessagesReceivedQueueResponse,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use prost::Message;

use crate::updates::types::{ConfirmDeliveryResult, UpdatesStorageError};

/// Supplies scoped storage and application fallback for the two compatibility ACK methods.
pub trait DeliveryAckHost: Send + Sync {
    /// Returns the fallback app for clients that lack a positive scope.
    fn default_app_id(&self) -> i64;

    /// Confirms a QTS position for this device.
    fn confirm_qts(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        qts: i64,
    ) -> ProtocolResult<()>;

    /// Confirms a device delivery sequence.
    fn confirm_delivery(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        seq: i64,
    ) -> Result<ConfirmDeliveryResult, UpdatesStorageError>;

    /// Resolves a registered transport ID in this device scope and confirms its delivery sequence.
    fn confirm_delivery_msg_id(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        msg_id: i64,
    ) -> Result<ConfirmDeliveryResult, UpdatesStorageError>;
}

/// Decodes a typed compatibility ACK request.
fn decode_request<T: Message + Default>(params: &[u8]) -> ProtocolResult<T> {
    T::decode(params).map_err(|e| ProtocolError::DecodingError(e.to_string()))
}

/// Uses the authenticated application scope or the host's configured fallback.
fn context_app_id(context: &RpcContext, host: &(impl DeliveryAckHost + ?Sized)) -> i64 {
    context
        .app_id()
        .filter(|value| *value > 0)
        .unwrap_or_else(|| host.default_app_id())
}

/// Confirms legacy L1 delivery when the host has a queue backend.
fn confirm_l1_delivery_from_received_queue(
    host: &(impl DeliveryAckHost + ?Sized),
    app_id: i64,
    user_id: i64,
    device_id: i64,
    max_qts: i32,
) -> ProtocolResult<()> {
    match host.confirm_delivery(app_id, user_id, device_id, i64::from(max_qts)) {
        Ok(result) => {
            tracing::info!(
                method = "messages.receivedQueue",
                app_id = result.app_id,
                user_id = result.user_id,
                device_id = result.device_id,
                acked_seq = result.acked_seq,
                last_pushed_seq = result.last_pushed_seq,
                deleted_count = result.deleted_count,
                "l1 delivery confirm audit"
            );
            Ok(())
        }
        Err(UpdatesStorageError::Unavailable(reason)) => {
            tracing::debug!(
                method = "messages.receivedQueue",
                app_id,
                user_id,
                device_id,
                max_qts,
                reason = %reason,
                "l1 delivery confirm skipped"
            );
            Ok(())
        }
        Err(error) => Err(ProtocolError::InternalError(error.to_string())),
    }
}

/// Real `messages.receivedQueue` handler for legacy secret-chat QTS ack.
pub struct MessagesReceivedQueueHandler<H: ?Sized> {
    host: Arc<H>,
}

impl<H: DeliveryAckHost + ?Sized> MessagesReceivedQueueHandler<H> {
    /// Uses the host's configured application fallback and scoped acknowledgement storage.
    pub fn new(host: Arc<H>) -> Self {
        Self { host }
    }
}

impl<H: DeliveryAckHost + ?Sized> RpcHandler for MessagesReceivedQueueHandler<H> {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let user_id = context
            .user_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".to_string()))?;
        let request: MessagesReceivedQueueRequest = decode_request(params)?;
        if request.max_qts < 0 {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "PERSISTENT_TIMESTAMP_INVALID".to_string(),
            });
        }

        let app_id = context_app_id(context, self.host.as_ref());
        let device_id = context.device_id();
        tracing::info!(
            method = "messages.receivedQueue",
            app_id,
            user_id,
            device_id,
            max_qts = request.max_qts,
            "qts confirm audit"
        );
        self.host
            .confirm_qts(app_id, user_id, device_id, i64::from(request.max_qts))?;
        confirm_l1_delivery_from_received_queue(
            self.host.as_ref(),
            app_id,
            user_id,
            device_id,
            request.max_qts,
        )?;

        Ok(MessagesReceivedQueueResponse { result: Vec::new() }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesReceivedqueue as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Real `messages.msgsAck` handler for transport msg_id based L1 delivery ACK.
pub struct MessagesMsgsAckHandler<H: ?Sized> {
    host: Arc<H>,
}

impl<H: DeliveryAckHost + ?Sized> MessagesMsgsAckHandler<H> {
    /// Uses the host's configured application fallback and scoped acknowledgement storage.
    pub fn new(host: Arc<H>) -> Self {
        Self { host }
    }
}

impl<H: DeliveryAckHost + ?Sized> RpcHandler for MessagesMsgsAckHandler<H> {
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let user_id = context
            .user_id()
            .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".to_string()))?;
        let request: MessagesMsgsAckRequest = decode_request(params)?;
        if request.msg_ids.is_empty() {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "MSG_IDS_EMPTY".to_string(),
            });
        }
        if request.msg_ids.iter().any(|msg_id| *msg_id <= 0) {
            return Err(ProtocolError::RpcError {
                code: 400,
                message: "MSG_ID_INVALID".to_string(),
            });
        }

        let app_id = context_app_id(context, self.host.as_ref());
        let device_id = context.device_id();
        let mut acked_msg_ids = Vec::with_capacity(request.msg_ids.len());
        for msg_id in request.msg_ids {
            let result = self
                .host
                .confirm_delivery_msg_id(app_id, user_id, device_id, msg_id)
                .map_err(|error| ProtocolError::RpcError {
                    code: 400,
                    message: error.to_string(),
                })?;
            tracing::info!(
                method = "messages.msgsAck",
                app_id = result.app_id,
                user_id = result.user_id,
                device_id = result.device_id,
                msg_id,
                acked_seq = result.acked_seq,
                last_pushed_seq = result.last_pushed_seq,
                deleted_count = result.deleted_count,
                "l1 transport msg_id ack audit"
            );
            acked_msg_ids.push(msg_id);
        }

        Ok(MessagesMsgsAckResponse { acked_msg_ids }.encode_to_vec())
    }

    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesMsgsack as i32
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}
