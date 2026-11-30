//! Platform registration and scoped storage adapter for compatibility ACK methods.

use std::sync::Arc;

use im_protocol::error::ProtocolResult;
use im_protocol::protocol::ApiMethodId;
use mp_im::protocol::delivery_ack::DeliveryAckHost;

use super::gateway::method_registry::{MethodMeta, MethodRegistry};
use crate::updates::manager::{ConfirmDeliveryResult, UpdatesManager};
use crate::updates::types::UpdatesStorageError;

/// Receives a legacy QTS confirmation through the platform updates manager.
pub type MessagesReceivedQueueHandler =
    mp_im::protocol::delivery_ack::MessagesReceivedQueueHandler<UpdatesManager>;

/// Confirms transport message IDs through the platform updates manager.
pub type MessagesMsgsAckHandler =
    mp_im::protocol::delivery_ack::MessagesMsgsAckHandler<UpdatesManager>;

impl DeliveryAckHost for UpdatesManager {
    fn default_app_id(&self) -> i64 {
        crate::config::get_default_app_id()
    }

    fn confirm_qts(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        qts: i64,
    ) -> ProtocolResult<()> {
        self.confirm_qts_for_app_device(app_id, user_id, device_id, qts)
    }

    fn confirm_delivery(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        seq: i64,
    ) -> Result<ConfirmDeliveryResult, UpdatesStorageError> {
        UpdatesManager::confirm_delivery(self, app_id, user_id, device_id, seq)
    }

    fn confirm_delivery_msg_id(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        msg_id: i64,
    ) -> Result<ConfirmDeliveryResult, UpdatesStorageError> {
        UpdatesManager::confirm_delivery_msg_id(self, app_id, user_id, device_id, msg_id)
    }
}

/// Register the production QTS confirmation handler before message stubs.
pub fn register_messages_received_queue_handler(
    registry: &mut MethodRegistry,
    updates_manager: Arc<UpdatesManager>,
) {
    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesReceivedqueue as i32,
            name: "messages.receivedQueue".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesReceivedQueueHandler::new(updates_manager)),
    );
}

/// Register the production transport ACK handler before message stubs.
pub fn register_messages_msgs_ack_handler(
    registry: &mut MethodRegistry,
    updates_manager: Arc<UpdatesManager>,
) {
    registry.register(
        MethodMeta {
            method_id: ApiMethodId::ApiMessagesMsgsack as i32,
            name: "messages.msgsAck".to_string(),
            mutating: true,
            requires_auth: true,
            revoke_time_limit: None,
        },
        Box::new(MessagesMsgsAckHandler::new(updates_manager)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::error::ProtocolError;
    use im_protocol::protocol::UkUpdate;
    use im_protocol::protocol::{
        MessagesMsgsAckRequest, MessagesMsgsAckResponse, MessagesReceivedQueueRequest,
        MessagesReceivedQueueResponse,
    };
    use im_protocol::rpc_context::RpcContext;
    use im_protocol::server::rpc::RpcHandler;
    use prost::Message;

    fn context_for_user_app_device(user_id: i64, app_id: i64, device_id: i64) -> RpcContext {
        RpcContext::builder()
            .connection_id("received-queue-test".to_string())
            .session_id(1)
            .device_id(device_id)
            .user_id(Some(user_id))
            .app_id(Some(app_id))
            .request_id(1)
            .method_id(ApiMethodId::ApiMessagesReceivedqueue as i32)
            .build()
    }

    fn msgs_ack_context_for_user_app_device(
        user_id: i64,
        app_id: i64,
        device_id: i64,
    ) -> RpcContext {
        RpcContext::builder()
            .connection_id("msgs-ack-test".to_string())
            .session_id(1)
            .device_id(device_id)
            .user_id(Some(user_id))
            .app_id(Some(app_id))
            .request_id(1)
            .method_id(ApiMethodId::ApiMessagesMsgsack as i32)
            .build()
    }

    #[test]
    fn received_queue_confirms_qts_and_l1_delivery_for_current_device() {
        let manager = Arc::new(UpdatesManager::with_new_backend_forced(Arc::new(
            crate::messaging::update_state::UpdateStateManager::new(),
        )));
        manager
            .write_device_seq_update(
                9,
                42,
                3,
                100,
                vec![
                    UkUpdate { kind: None },
                    UkUpdate { kind: None },
                    UkUpdate { kind: None },
                ],
            )
            .expect("device seq write should succeed");

        let handler = MessagesReceivedQueueHandler::new(Arc::clone(&manager));
        let request = MessagesReceivedQueueRequest { max_qts: 2 };
        let context = context_for_user_app_device(42, 9, 3);
        let response = handler
            .handle(&context, &request.encode_to_vec())
            .expect("receivedQueue should succeed");
        let decoded = MessagesReceivedQueueResponse::decode(response.as_slice())
            .expect("response should decode");
        assert!(decoded.result.is_empty());

        assert_eq!(manager.current_confirmed_qts_for_app_device(9, 42, 3), 2);
        let stale_ack = manager
            .confirm_delivery(9, 42, 3, 0)
            .expect("stale delivery ack should read current cursor");
        assert_eq!(stale_ack.last_pushed_seq, 2);
        assert_eq!(stale_ack.deleted_count, 0);
        let later_ack = manager
            .confirm_delivery(9, 42, 3, 3)
            .expect("later delivery ack should clear remaining item");
        assert_eq!(later_ack.last_pushed_seq, 3);
        assert_eq!(
            later_ack.deleted_count, 1,
            "receivedQueue(max_qts=2) should have already removed seq 1 and 2"
        );
    }

    #[test]
    fn received_queue_keeps_legacy_qts_behavior_when_l1_backend_is_unavailable() {
        let manager = Arc::new(UpdatesManager::with_legacy_backend_forced(Arc::new(
            crate::messaging::update_state::UpdateStateManager::new(),
        )));
        let handler = MessagesReceivedQueueHandler::new(Arc::clone(&manager));
        let request = MessagesReceivedQueueRequest { max_qts: 7 };
        let context = context_for_user_app_device(42, 9, 3);

        let response = handler
            .handle(&context, &request.encode_to_vec())
            .expect("legacy receivedQueue should still succeed");
        let decoded = MessagesReceivedQueueResponse::decode(response.as_slice())
            .expect("response should decode");

        assert!(decoded.result.is_empty());
        assert_eq!(manager.current_confirmed_qts_for_app_device(9, 42, 3), 7);
    }

    #[test]
    fn msgs_ack_confirms_registered_l1_msg_id_and_cleans_queue() {
        let manager = Arc::new(UpdatesManager::with_new_backend_forced(Arc::new(
            crate::messaging::update_state::UpdateStateManager::new(),
        )));
        manager
            .write_device_seq_update(
                9,
                42,
                3,
                100,
                vec![
                    UkUpdate { kind: None },
                    UkUpdate { kind: None },
                    UkUpdate { kind: None },
                ],
            )
            .expect("device seq write should succeed");
        manager
            .register_delivery_msg_id(9, 42, 3, 8_000, 2)
            .expect("msg_id mapping should register");

        let handler = MessagesMsgsAckHandler::new(Arc::clone(&manager));
        let request = MessagesMsgsAckRequest {
            msg_ids: vec![8_000],
        };
        let context = msgs_ack_context_for_user_app_device(42, 9, 3);

        let response = handler
            .handle(&context, &request.encode_to_vec())
            .expect("msgs_ack should succeed for registered L1 msg_id");
        let decoded =
            MessagesMsgsAckResponse::decode(response.as_slice()).expect("response should decode");

        assert_eq!(decoded.acked_msg_ids, vec![8_000]);
        let stale_ack = manager
            .confirm_delivery(9, 42, 3, 0)
            .expect("stale ack should read current cursor");
        assert_eq!(stale_ack.last_pushed_seq, 2);
        assert_eq!(stale_ack.deleted_count, 0);
        let later_ack = manager
            .confirm_delivery(9, 42, 3, 3)
            .expect("later ack should clear remaining item");
        assert_eq!(later_ack.deleted_count, 1);
    }

    #[test]
    fn msgs_ack_rejects_unknown_msg_id_without_advancing_cursor() {
        let manager = Arc::new(UpdatesManager::with_new_backend_forced(Arc::new(
            crate::messaging::update_state::UpdateStateManager::new(),
        )));
        manager
            .write_device_seq_update(
                9,
                42,
                3,
                100,
                vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
            )
            .expect("device seq write should succeed");

        let handler = MessagesMsgsAckHandler::new(Arc::clone(&manager));
        let request = MessagesMsgsAckRequest {
            msg_ids: vec![8_404],
        };
        let context = msgs_ack_context_for_user_app_device(42, 9, 3);

        let error = handler
            .handle(&context, &request.encode_to_vec())
            .expect_err("unknown msg_id must be rejected");
        match error {
            ProtocolError::RpcError { code, message } => {
                assert_eq!(code, 400);
                assert!(
                    message.contains("mapping not found"),
                    "unexpected error message: {message}"
                );
            }
            other => panic!("unexpected error: {other:?}"),
        }

        let stale_ack = manager
            .confirm_delivery(9, 42, 3, 0)
            .expect("stale ack should read current cursor");
        assert_eq!(stale_ack.last_pushed_seq, 0);
        assert_eq!(stale_ack.deleted_count, 0);
        let later_ack = manager
            .confirm_delivery(9, 42, 3, 2)
            .expect("later ack should still clear both queued items");
        assert_eq!(later_ack.last_pushed_seq, 2);
        assert_eq!(
            later_ack.deleted_count, 2,
            "unknown msgs_ack must not delete queued L1 records"
        );
    }
}
