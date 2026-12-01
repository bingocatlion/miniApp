#![cfg(feature = "server")]

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use mp_im::routing::storage_management::{
    CleanupIntegrity, RetentionPolicy, StorageManager, StorageMessage, StorageReader,
};

/// A record supplied by the embedding application's message store.
#[derive(Clone)]
struct Record {
    created_at: DateTime<Utc>,
    content: &'static str,
}

impl StorageMessage for Record {
    fn created_at(&self) -> DateTime<Utc> {
        self.created_at
    }

    fn sender_id(&self) -> i64 {
        7
    }

    fn content(&self) -> &str {
        self.content
    }
}

/// Supplies the first page of test records through the reader interface.
struct Store(Vec<Record>);

#[async_trait]
impl StorageReader for Store {
    type Message = Record;
    type Error = String;

    async fn read_first_page(&self, user_id: i64, page_size: u32) -> Result<Vec<Record>, String> {
        assert_eq!((user_id, page_size), (0, 1000));
        Ok(self.0.clone())
    }

    fn integrity_error(&self) -> String {
        "retention candidate rejected".into()
    }
}

/// Verifies the original metadata policy and record selection.
struct Integrity;

#[async_trait]
impl CleanupIntegrity<Record, String> for Integrity {
    async fn validate_cleanup_integrity(
        &self,
        messages: &[Record],
        preserve_metadata: bool,
    ) -> Result<bool, String> {
        assert!(preserve_metadata);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, "old message");
        Ok(true)
    }
}

/// The standalone manager sends only expired candidates to the integrity check.
#[tokio::test]
async fn should_assess_only_expired_messages_from_the_injected_reader() {
    let now = Utc::now();
    let manager = StorageManager::new(
        Arc::new(Store(vec![
            Record {
                created_at: now,
                content: "fresh message",
            },
            Record {
                created_at: now - Duration::days(3),
                content: "old message",
            },
        ])),
        Arc::new(Integrity),
        RetentionPolicy {
            max_age_days: 1,
            max_messages_per_conversation: None,
            max_storage_bytes: None,
            ..RetentionPolicy::default()
        },
    );

    let assessed = manager.execute_cleanup().await.unwrap();
    assert_eq!(assessed.messages_deleted, 1);
    assert_eq!(assessed.storage_freed_bytes, "old message".len() as u64);
    assert_eq!(assessed.conversations_affected, 1);
    assert!(assessed.encryption_integrity_maintained);
    assert!(assessed.errors_encountered.is_empty());
    assert_eq!(
        manager
            .get_storage_stats()
            .await
            .unwrap()
            .cleanup_operations_count,
        1
    );
}
