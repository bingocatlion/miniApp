//! Adapts the platform message repository to the shared IM offline worker.

use async_trait::async_trait;
use uuid::Uuid;

use crate::repository::MessageRepository;
use mp_im::routing::offline::{OfflineMessageStore, OfflineStoreError};

pub use mp_im::routing::offline::{OfflineHandlerConfig, OfflineMessage, OfflineStats};

/// Runs the shared offline worker against an existing platform repository.
pub type OfflineMessageHandler =
    mp_im::routing::offline::OfflineMessageHandler<dyn MessageRepository>;

#[async_trait]
impl OfflineMessageStore for dyn MessageRepository {
    async fn store_offline_message(
        &self,
        message: &OfflineMessage,
    ) -> Result<(), OfflineStoreError> {
        MessageRepository::store_offline_message(self, message)
            .await
            .map_err(Into::into)
    }

    async fn update_offline_message(
        &self,
        message: &OfflineMessage,
    ) -> Result<(), OfflineStoreError> {
        MessageRepository::update_offline_message(self, message)
            .await
            .map_err(Into::into)
    }

    async fn delete_offline_message(&self, message_id: Uuid) -> Result<(), OfflineStoreError> {
        MessageRepository::delete_offline_message(self, message_id)
            .await
            .map_err(Into::into)
    }

    async fn load_all_offline_messages(&self) -> Result<Vec<OfflineMessage>, OfflineStoreError> {
        MessageRepository::load_all_offline_messages(self)
            .await
            .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::messaging::models::{Message, MessageTarget, MessageType};
    use crate::repository::mock_message_repository::MockMessageRepository;

    /// The platform constructor still restores and acknowledges messages using its repository.
    #[tokio::test]
    async fn should_restore_and_acknowledge_through_the_platform_repository() {
        let repository: Arc<dyn MessageRepository> = Arc::new(MockMessageRepository::new());
        let message = OfflineMessage::new(
            Message {
                id: Uuid::new_v4(),
                message_type: MessageType::Notification,
                sender: Some(1),
                target: MessageTarget::User(2),
                content: "persisted message".into(),
                timestamp: chrono::Utc::now(),
                required_permissions: vec![],
            },
            2,
        );
        MessageRepository::store_offline_message(repository.as_ref(), &message)
            .await
            .unwrap();

        let worker =
            OfflineMessageHandler::new(OfflineHandlerConfig::default(), repository.clone())
                .await
                .unwrap();
        let delivered = worker
            .process_user_queue(2, |message| {
                assert_eq!(message.content, "persisted message");
                Box::pin(async { Ok(true) })
            })
            .await
            .unwrap();

        assert_eq!(delivered, 1);
        assert!(
            MessageRepository::load_all_offline_messages(repository.as_ref())
                .await
                .unwrap()
                .is_empty()
        );
    }
}
