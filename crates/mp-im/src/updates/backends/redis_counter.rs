//! Redis 独立计数器实现（P5-5-1）。

use crate::updates::traits::counters::{
    AccountSeqCounter, DeliverySeqCounter, PtsCounter, QtsCounter, SeqCounter,
};
use crate::updates::types::{UpdatePartitionKey, UpdatesStorageError};
use mp_infra::redis_state::{RedisStateClient, RedisStateConnection};

/// Redis 独立计数器存储。
///
/// 约定键格式：
/// `"{prefix}:{partition_key}:{counter}"`
/// 例如：`updates:u:9:42:pts`
#[derive(Debug, Clone)]
pub struct RedisCounterStore {
    client: RedisStateClient,
    key_prefix: String,
}

impl RedisCounterStore {
    /// 使用 Redis URL 与键前缀构建计数器。
    pub fn new(redis_url: &str, key_prefix: impl Into<String>) -> Result<Self, String> {
        let client = RedisStateClient::open(redis_url)
            .map_err(|err| format!("create redis client failed: {err}"))?;
        Ok(Self::with_client(client, key_prefix))
    }

    /// 使用已有 Redis client 构建计数器。
    pub fn with_client(client: RedisStateClient, key_prefix: impl Into<String>) -> Self {
        Self {
            client,
            key_prefix: key_prefix.into(),
        }
    }

    fn key_for(&self, partition: UpdatePartitionKey, counter_name: &str) -> String {
        format!(
            "{}:{}:{}",
            self.key_prefix,
            partition.to_db_key(),
            counter_name
        )
    }

    fn redis_connection(&self) -> Result<RedisStateConnection, UpdatesStorageError> {
        self.client.connect().map_err(|err| {
            UpdatesStorageError::ConnectionPool(format!("redis get_connection failed: {err}"))
        })
    }

    fn incr_counter(
        &self,
        partition: UpdatePartitionKey,
        counter_name: &str,
    ) -> Result<i64, UpdatesStorageError> {
        self.incr_counter_by(partition, counter_name, 1)
    }

    fn incr_counter_by(
        &self,
        partition: UpdatePartitionKey,
        counter_name: &str,
        count: i64,
    ) -> Result<i64, UpdatesStorageError> {
        if count <= 0 {
            return Err(UpdatesStorageError::QueryFailed(format!(
                "redis counter increment must be positive, got {count}"
            )));
        }
        let redis_key = self.key_for(partition, counter_name);
        let mut conn = self.redis_connection()?;
        conn.increment(&redis_key, count)
            .map_err(|err| UpdatesStorageError::QueryFailed(format!("redis INCR failed: {err}")))
    }

    fn current_counter(
        &self,
        partition: UpdatePartitionKey,
        counter_name: &str,
    ) -> Result<i64, UpdatesStorageError> {
        let redis_key = self.key_for(partition, counter_name);
        let mut conn = self.redis_connection()?;
        let value = conn
            .get_integer(&redis_key)
            .map_err(|err| UpdatesStorageError::QueryFailed(format!("redis GET failed: {err}")))?;
        Ok(value.unwrap_or(0))
    }

    fn set_counter(
        &self,
        partition: UpdatePartitionKey,
        counter_name: &str,
        value: i64,
    ) -> Result<(), UpdatesStorageError> {
        let redis_key = self.key_for(partition, counter_name);
        let mut conn = self.redis_connection()?;
        conn.set_integer(&redis_key, value)
            .map_err(|err| UpdatesStorageError::QueryFailed(format!("redis SET failed: {err}")))
    }

    fn delete_counter(
        &self,
        partition: UpdatePartitionKey,
        counter_name: &str,
    ) -> Result<(), UpdatesStorageError> {
        let redis_key = self.key_for(partition, counter_name);
        let mut conn = self.redis_connection()?;
        conn.delete(&redis_key)
            .map_err(|err| UpdatesStorageError::QueryFailed(format!("redis DEL failed: {err}")))?;
        Ok(())
    }

    fn update_counter_monotonic(
        &self,
        partition: UpdatePartitionKey,
        counter_name: &str,
        value: i64,
    ) -> Result<(), UpdatesStorageError> {
        let current = self.current_counter(partition, counter_name)?;
        if value > current {
            self.set_counter(partition, counter_name, value)?;
        }
        Ok(())
    }
}

impl PtsCounter for RedisCounterStore {
    fn next_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.incr_counter(key, "pts")
    }

    fn advance_pts(&self, key: UpdatePartitionKey, count: i32) -> Result<i64, UpdatesStorageError> {
        self.incr_counter_by(key, "pts", count as i64)
    }

    fn current_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_counter(key, "pts")
    }

    fn advance_pts_to(
        &self,
        key: UpdatePartitionKey,
        target_pts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.update_counter_monotonic(key, "pts", target_pts)
    }

    fn reset_pts(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.delete_counter(key, "pts")?;
        self.delete_counter(key, "deleted_pts")?;
        Ok(())
    }

    fn get_deleted_pts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_counter(key, "deleted_pts")
    }

    fn set_deleted_pts(
        &self,
        key: UpdatePartitionKey,
        pts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.set_counter(key, "deleted_pts", pts)
    }
}

impl SeqCounter for RedisCounterStore {
    fn next_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.incr_counter(key, "seq")
    }

    fn current_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_counter(key, "seq")
    }

    fn reset_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.delete_counter(key, "seq")
    }
}

impl AccountSeqCounter for RedisCounterStore {
    fn next_account_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.incr_counter(key, "account_seq")
    }

    fn current_account_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_counter(key, "account_seq")
    }

    fn reset_account_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.delete_counter(key, "account_seq")
    }
}

impl DeliverySeqCounter for RedisCounterStore {
    fn next_delivery_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.incr_counter(key, "delivery_seq")
    }

    fn advance_delivery_seq(
        &self,
        key: UpdatePartitionKey,
        count: i64,
    ) -> Result<i64, UpdatesStorageError> {
        self.incr_counter_by(key, "delivery_seq", count)
    }

    fn current_delivery_seq(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_counter(key, "delivery_seq")
    }

    fn reset_delivery_seq(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.delete_counter(key, "delivery_seq")
    }
}

impl QtsCounter for RedisCounterStore {
    fn next_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.incr_counter(key, "qts")
    }

    fn advance_qts(&self, key: UpdatePartitionKey, count: i32) -> Result<i64, UpdatesStorageError> {
        self.incr_counter_by(key, "qts", count as i64)
    }

    fn current_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_counter(key, "qts")
    }

    fn advance_qts_to(
        &self,
        key: UpdatePartitionKey,
        target_qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.update_counter_monotonic(key, "qts", target_qts)
    }

    fn reset_qts(&self, key: UpdatePartitionKey) -> Result<(), UpdatesStorageError> {
        self.delete_counter(key, "qts")?;
        self.delete_counter(key, "confirmed_qts")?;
        self.delete_counter(key, "deleted_qts")?;
        Ok(())
    }

    fn update_confirmed_qts(
        &self,
        key: UpdatePartitionKey,
        qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.update_counter_monotonic(key, "confirmed_qts", qts)
    }

    fn get_confirmed_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_counter(key, "confirmed_qts")
    }

    fn get_deleted_qts(&self, key: UpdatePartitionKey) -> Result<i64, UpdatesStorageError> {
        self.current_counter(key, "deleted_qts")
    }

    fn set_deleted_qts(
        &self,
        key: UpdatePartitionKey,
        qts: i64,
    ) -> Result<(), UpdatesStorageError> {
        self.set_counter(key, "deleted_qts", qts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redis_counter_key_format_for_user_partition() {
        let client = RedisStateClient::open("redis://127.0.0.1/")
            .expect("redis client url parse should succeed");
        let store = RedisCounterStore::with_client(client, "updates");
        let key = store.key_for(
            UpdatePartitionKey::User {
                app_id: 9,
                user_id: 42,
            },
            "pts",
        );
        let partition = UpdatePartitionKey::User {
            app_id: 9,
            user_id: 42,
        };
        assert_eq!(key, format!("updates:{}:pts", partition.to_db_key()));
    }

    #[test]
    fn redis_counter_key_format_for_channel_partition() {
        let client = RedisStateClient::open("redis://127.0.0.1/")
            .expect("redis client url parse should succeed");
        let store = RedisCounterStore::with_client(client, "updates");
        let key = store.key_for(
            UpdatePartitionKey::Channel {
                app_id: 9,
                channel_id: 777,
            },
            "seq",
        );
        let partition = UpdatePartitionKey::Channel {
            app_id: 9,
            channel_id: 777,
        };
        assert_eq!(key, format!("updates:{}:seq", partition.to_db_key()));
    }

    #[test]
    fn redis_counter_new_rejects_invalid_url() {
        let result = RedisCounterStore::new("://bad-url", "updates");
        assert!(result.is_err());
    }

    #[test]
    fn redis_counter_store_implements_all_four_layer_counter_traits() {
        fn assert_pts_counter<T: PtsCounter>() {}
        fn assert_qts_counter<T: QtsCounter>() {}
        fn assert_seq_counter<T: SeqCounter>() {}
        fn assert_account_seq_counter<T: AccountSeqCounter>() {}
        fn assert_delivery_seq_counter<T: DeliverySeqCounter>() {}

        assert_pts_counter::<RedisCounterStore>();
        assert_qts_counter::<RedisCounterStore>();
        assert_seq_counter::<RedisCounterStore>();
        assert_account_seq_counter::<RedisCounterStore>();
        assert_delivery_seq_counter::<RedisCounterStore>();
    }
}
