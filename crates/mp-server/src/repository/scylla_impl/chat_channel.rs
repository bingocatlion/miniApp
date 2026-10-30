//! ScyllaDB Chat/Channel 仓储实现（状态驱动）

use std::sync::Arc;

use async_trait::async_trait;
use scylla::client::session::Session;

use crate::repository::state_backed_chat_channel::{
    ChatChannelStateStorage, PersistedChatChannelState,
};
use crate::repository::RepositoryError;

const STATE_PARTITION: &str = "chat_channel";
const STATE_KEY: &str = "global";

#[derive(Clone)]
pub struct ScyllaChatChannelStateStorage {
    session: Arc<Session>,
}

impl ScyllaChatChannelStateStorage {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS chat_channel_state (\
                    partition text,\
                    key text,\
                    payload text,\
                    updated_at timestamp,\
                    PRIMARY KEY ((partition), key)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(())
    }
}

#[async_trait]
impl ChatChannelStateStorage for ScyllaChatChannelStateStorage {
    async fn load_state(&self) -> Result<PersistedChatChannelState, RepositoryError> {
        self.init_schema().await?;

        let query = "SELECT payload FROM chat_channel_state WHERE partition = ? AND key = ?";
        let result = self
            .session
            .query_unpaged(query, (STATE_PARTITION, STATE_KEY))
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        if let Some((payload,)) = rows
            .maybe_first_row::<(String,)>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            serde_json::from_str::<PersistedChatChannelState>(&payload)
                .map_err(|e| RepositoryError::Serialization(e.to_string()))
        } else {
            Ok(PersistedChatChannelState::default())
        }
    }

    async fn save_state(&self, state: &PersistedChatChannelState) -> Result<(), RepositoryError> {
        self.init_schema().await?;

        let payload = serde_json::to_string(state)
            .map_err(|e| RepositoryError::Serialization(e.to_string()))?;
        let now = chrono::Utc::now();
        self.session
            .query_unpaged(
                "INSERT INTO chat_channel_state (partition, key, payload, updated_at) VALUES (?, ?, ?, ?)",
                (STATE_PARTITION, STATE_KEY, payload, now),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(())
    }
}
