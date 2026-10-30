//! PostgreSQL服务器存储实现
//!
//! 使用Diesel ORM和异步连接池（diesel-async）
//! 支持生产级别的数据库存储

use super::{DeviceRecord, RandomRecord, ServerStorage, StorageStats};
use crate::error::{ProtocolError, ProtocolResult};
use async_trait::async_trait;
use diesel::QueryableByName;

/// PostgreSQL服务器存储实现
///
/// 使用Diesel ORM和异步连接池（diesel-async）
/// 支持生产级别的数据库存储
#[cfg(feature = "server-storage-postgres")]
pub struct PostgresServerStorage {
    db_url: String,
}

#[cfg(feature = "server-storage-postgres")]
impl PostgresServerStorage {
    /// 创建新的PostgreSQL存储实例
    ///
    /// # 参数
    /// - `db_url`: PostgreSQL连接字符串，例如
    ///   `postgresql://user:password@localhost:5432/device_auth`
    pub fn new(db_url: &str) -> Self {
        Self {
            db_url: db_url.to_string(),
        }
    }

    /// 初始化数据库表结构
    ///
    /// 创建必要的表：device_ids, device_records, randoms
    /// 这应该在应用启动时调用一次
    pub async fn init(&self) -> ProtocolResult<()> {
        use diesel_async::pg::AsyncPgConnection;
        use diesel_async::{AsyncConnection, RunQueryDsl};

        let mut conn = AsyncPgConnection::establish(&self.db_url)
            .await
            .map_err(|e| {
                ProtocolError::InternalError(format!("Failed to connect to PostgreSQL: {}", e))
            })?;

        // 创建device_ids表
        diesel::sql_query(
            r#"
            CREATE TABLE IF NOT EXISTS device_ids (
                id SERIAL PRIMARY KEY,
                device_id VARCHAR(255) UNIQUE NOT NULL,
                created_at BIGINT NOT NULL,
                updated_at BIGINT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_device_ids_device_id ON device_ids(device_id);
            "#,
        )
        .execute(&mut conn)
        .await
        .map_err(|e| {
            ProtocolError::InternalError(format!("Failed to create device_ids table: {}", e))
        })?;

        // 创建device_records表
        diesel::sql_query(
            r#"
            CREATE TABLE IF NOT EXISTS device_records (
                id SERIAL PRIMARY KEY,
                device_id VARCHAR(255) UNIQUE NOT NULL,
                symmetric_key BYTEA NOT NULL,
                device_info TEXT,
                user_id BIGINT,
                created_at BIGINT NOT NULL,
                expires_at BIGINT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_device_records_device_id ON device_records(device_id);
            CREATE INDEX IF NOT EXISTS idx_device_records_expires_at ON device_records(expires_at);
            CREATE INDEX IF NOT EXISTS idx_device_records_user_id ON device_records(user_id);
            "#,
        )
        .execute(&mut conn)
        .await
        .map_err(|e| {
            ProtocolError::InternalError(format!("Failed to create device_records table: {}", e))
        })?;

        // 创建randoms表
        diesel::sql_query(
            r#"
            CREATE TABLE IF NOT EXISTS randoms (
                id SERIAL PRIMARY KEY,
                random_key VARCHAR(255) UNIQUE NOT NULL,
                random_value BYTEA NOT NULL,
                device_id VARCHAR(255),
                created_at BIGINT NOT NULL,
                expires_at BIGINT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_randoms_random_key ON randoms(random_key);
            CREATE INDEX IF NOT EXISTS idx_randoms_device_id ON randoms(device_id);
            CREATE INDEX IF NOT EXISTS idx_randoms_expires_at ON randoms(expires_at);
            "#,
        )
        .execute(&mut conn)
        .await
        .map_err(|e| {
            ProtocolError::InternalError(format!("Failed to create randoms table: {}", e))
        })?;

        Ok(())
    }
}

#[cfg(feature = "server-storage-postgres")]
#[async_trait]
impl ServerStorage for PostgresServerStorage {
    async fn device_id_exists(&self, device_id: i64) -> ProtocolResult<bool> {
        use diesel::sql_types::Bool;
        use diesel_async::pg::AsyncPgConnection;
        use diesel_async::{AsyncConnection, RunQueryDsl};

        let mut conn = AsyncPgConnection::establish(&self.db_url)
            .await
            .map_err(|e| {
                ProtocolError::InternalError(format!("Database connection failed: {}", e))
            })?;

        #[derive(QueryableByName)]
        struct ExistsResult {
            #[diesel(sql_type = Bool)]
            exists: bool,
        }

        let result = diesel::sql_query(
            "SELECT EXISTS(SELECT 1 FROM device_ids WHERE device_id = $1) as exists",
        )
        .bind::<diesel::sql_types::BigInt, _>(device_id)
        .get_result::<ExistsResult>(&mut conn)
        .await
        .map_err(|e| ProtocolError::InternalError(format!("Query failed: {}", e)))?;

        Ok(result.exists)
    }

    async fn store_device_id(&self, device_id: i64) -> ProtocolResult<()> {
        use diesel_async::pg::AsyncPgConnection;
        use diesel_async::{AsyncConnection, RunQueryDsl};

        let mut conn = AsyncPgConnection::establish(&self.db_url)
            .await
            .map_err(|e| {
                ProtocolError::InternalError(format!("Database connection failed: {}", e))
            })?;

        let now = crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        diesel::sql_query(
            "INSERT INTO device_ids (device_id, created_at, updated_at) VALUES ($1, $2, $2) \
             ON CONFLICT (device_id) DO NOTHING",
        )
        .bind::<diesel::sql_types::BigInt, _>(device_id)
        .bind::<diesel::sql_types::BigInt, _>(now)
        .execute(&mut conn)
        .await
        .map_err(|e| ProtocolError::InternalError(format!("Insert failed: {}", e)))?;

        Ok(())
    }

    async fn get_all_device_ids(&self) -> ProtocolResult<Vec<i64>> {
        use diesel::sql_types::BigInt;
        use diesel_async::pg::AsyncPgConnection;
        use diesel_async::{AsyncConnection, RunQueryDsl};

        let mut conn = AsyncPgConnection::establish(&self.db_url)
            .await
            .map_err(|e| {
                ProtocolError::InternalError(format!("Database connection failed: {}", e))
            })?;

        #[derive(QueryableByName)]
        struct DeviceIdResult {
            #[diesel(sql_type = BigInt)]
            device_id: i64,
        }

        let results =
            diesel::sql_query("SELECT device_id FROM device_ids ORDER BY created_at DESC")
                .load::<DeviceIdResult>(&mut conn)
                .await
                .map_err(|e| ProtocolError::InternalError(format!("Query failed: {}", e)))?;

        Ok(results.into_iter().map(|r| r.device_id).collect())
    }

    async fn store_device_record(&self, record: DeviceRecord) -> ProtocolResult<()> {
        use diesel_async::pg::AsyncPgConnection;
        use diesel_async::{AsyncConnection, RunQueryDsl};

        let mut conn = AsyncPgConnection::establish(&self.db_url)
            .await
            .map_err(|e| {
                ProtocolError::InternalError(format!("Database connection failed: {}", e))
            })?;

        // 先确保device_id存在
        self.store_device_id(record.device_id).await?;

        diesel::sql_query(
            "INSERT INTO device_records (device_id, symmetric_key, device_info, user_id, created_at, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6) \
             ON CONFLICT (device_id) DO UPDATE SET symmetric_key = $2, device_info = $3, user_id = $4, expires_at = $6",
        )
        .bind::<diesel::sql_types::BigInt, _>(record.device_id)
        .bind::<diesel::sql_types::Binary, _>(&record.symmetric_key)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::Text>, _>(&record.device_info)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(record.user_id)
        .bind::<diesel::sql_types::BigInt, _>(record.created_at)
        .bind::<diesel::sql_types::BigInt, _>(record.expires_at)
        .execute(&mut conn)
        .await
        .map_err(|e| ProtocolError::InternalError(format!("Insert failed: {}", e)))?;

        Ok(())
    }

    async fn get_device_record(&self, device_id: i64) -> ProtocolResult<Option<DeviceRecord>> {
        use diesel::sql_types::{BigInt, Binary, Nullable, Text};
        use diesel_async::pg::AsyncPgConnection;
        use diesel_async::{AsyncConnection, RunQueryDsl};

        let mut conn = AsyncPgConnection::establish(&self.db_url)
            .await
            .map_err(|e| {
                ProtocolError::InternalError(format!("Database connection failed: {}", e))
            })?;

        let now = crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        #[derive(QueryableByName)]
        struct DeviceRecordResult {
            #[diesel(sql_type = BigInt)]
            device_id: i64,
            #[diesel(sql_type = Binary)]
            symmetric_key: Vec<u8>,
            #[diesel(sql_type = Nullable<Text>)]
            device_info: Option<String>,
            #[diesel(sql_type = Nullable<BigInt>)]
            user_id: Option<i64>,
            #[diesel(sql_type = BigInt)]
            created_at: i64,
            #[diesel(sql_type = BigInt)]
            expires_at: i64,
        }

        let result = diesel::sql_query(
            "SELECT device_id, symmetric_key, device_info, user_id, created_at, expires_at \
             FROM device_records WHERE device_id = $1 AND expires_at > $2",
        )
        .bind::<diesel::sql_types::BigInt, _>(device_id)
        .bind::<diesel::sql_types::BigInt, _>(now)
        .get_result::<DeviceRecordResult>(&mut conn)
        .await;

        match result {
            Ok(r) => Ok(Some(DeviceRecord {
                device_id: r.device_id,
                symmetric_key: r.symmetric_key,
                device_info: r.device_info,
                user_id: r.user_id,
                created_at: r.created_at,
                expires_at: r.expires_at,
            })),
            Err(diesel::result::Error::NotFound) => Ok(None),
            Err(e) => Err(ProtocolError::InternalError(format!("Query failed: {}", e))),
        }
    }

    async fn delete_device_record(&self, device_id: i64) -> ProtocolResult<()> {
        use diesel_async::pg::AsyncPgConnection;
        use diesel_async::{AsyncConnection, RunQueryDsl};

        let mut conn = AsyncPgConnection::establish(&self.db_url)
            .await
            .map_err(|e| {
                ProtocolError::InternalError(format!("Database connection failed: {}", e))
            })?;

        diesel::sql_query("DELETE FROM device_records WHERE device_id = $1")
            .bind::<diesel::sql_types::BigInt, _>(device_id)
            .execute(&mut conn)
            .await
            .map_err(|e| ProtocolError::InternalError(format!("Delete failed: {}", e)))?;

        Ok(())
    }

    async fn get_all_device_records(&self) -> ProtocolResult<Vec<DeviceRecord>> {
        use diesel::sql_types::{BigInt, Binary, Nullable, Text};
        use diesel_async::pg::AsyncPgConnection;
        use diesel_async::{AsyncConnection, RunQueryDsl};

        let mut conn = AsyncPgConnection::establish(&self.db_url)
            .await
            .map_err(|e| {
                ProtocolError::InternalError(format!("Database connection failed: {}", e))
            })?;

        let now = crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        #[derive(QueryableByName)]
        struct DeviceRecordResult {
            #[diesel(sql_type = BigInt)]
            device_id: i64,
            #[diesel(sql_type = Binary)]
            symmetric_key: Vec<u8>,
            #[diesel(sql_type = Nullable<Text>)]
            device_info: Option<String>,
            #[diesel(sql_type = Nullable<BigInt>)]
            user_id: Option<i64>,
            #[diesel(sql_type = BigInt)]
            created_at: i64,
            #[diesel(sql_type = BigInt)]
            expires_at: i64,
        }

        let results = diesel::sql_query(
            "SELECT device_id, symmetric_key, device_info, user_id, created_at, expires_at \
             FROM device_records WHERE expires_at > $1 ORDER BY created_at DESC",
        )
        .bind::<diesel::sql_types::BigInt, _>(now)
        .load::<DeviceRecordResult>(&mut conn)
        .await
        .map_err(|e| ProtocolError::InternalError(format!("Query failed: {}", e)))?;

        Ok(results
            .into_iter()
            .map(|r| DeviceRecord {
                device_id: r.device_id,
                symmetric_key: r.symmetric_key,
                device_info: r.device_info,
                user_id: r.user_id,
                created_at: r.created_at,
                expires_at: r.expires_at,
            })
            .collect())
    }

    async fn update_device_user_id(&self, device_id: i64, user_id: i64) -> ProtocolResult<bool> {
        use diesel_async::pg::AsyncPgConnection;
        use diesel_async::{AsyncConnection, RunQueryDsl};

        let mut conn = AsyncPgConnection::establish(&self.db_url)
            .await
            .map_err(|e| {
                ProtocolError::InternalError(format!("Database connection failed: {}", e))
            })?;

        let rows_affected =
            diesel::sql_query("UPDATE device_records SET user_id = $1 WHERE device_id = $2")
                .bind::<diesel::sql_types::BigInt, _>(user_id)
                .bind::<diesel::sql_types::BigInt, _>(device_id)
                .execute(&mut conn)
                .await
                .map_err(|e| ProtocolError::InternalError(format!("Update failed: {}", e)))?;

        Ok(rows_affected > 0)
    }

    async fn store_random(&self, random_key: &str, record: RandomRecord) -> ProtocolResult<()> {
        use diesel_async::pg::AsyncPgConnection;
        use diesel_async::{AsyncConnection, RunQueryDsl};

        let mut conn = AsyncPgConnection::establish(&self.db_url)
            .await
            .map_err(|e| {
                ProtocolError::InternalError(format!("Database connection failed: {}", e))
            })?;

        diesel::sql_query(
            "INSERT INTO randoms (random_key, random_value, device_id, created_at, expires_at) \
             VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (random_key) DO UPDATE SET random_value = $2, expires_at = $5",
        )
        .bind::<diesel::sql_types::Text, _>(random_key)
        .bind::<diesel::sql_types::Binary, _>(&record.value)
        .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(record.device_id)
        .bind::<diesel::sql_types::BigInt, _>(record.created_at)
        .bind::<diesel::sql_types::BigInt, _>(record.expires_at)
        .execute(&mut conn)
        .await
        .map_err(|e| ProtocolError::InternalError(format!("Insert failed: {}", e)))?;

        Ok(())
    }

    async fn get_random(&self, random_key: &str) -> ProtocolResult<Option<RandomRecord>> {
        use diesel::sql_types::{BigInt, Binary, Nullable};
        use diesel_async::pg::AsyncPgConnection;
        use diesel_async::{AsyncConnection, RunQueryDsl};

        let mut conn = AsyncPgConnection::establish(&self.db_url)
            .await
            .map_err(|e| {
                ProtocolError::InternalError(format!("Database connection failed: {}", e))
            })?;

        let now = crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        #[derive(QueryableByName)]
        struct RandomRecordResult {
            #[diesel(sql_type = Binary)]
            random_value: Vec<u8>,
            #[diesel(sql_type = Nullable<BigInt>)]
            device_id: Option<i64>,
            #[diesel(sql_type = BigInt)]
            created_at: i64,
            #[diesel(sql_type = BigInt)]
            expires_at: i64,
        }

        let result = diesel::sql_query(
            "SELECT random_value, device_id, created_at, expires_at \
             FROM randoms WHERE random_key = $1 AND expires_at > $2",
        )
        .bind::<diesel::sql_types::Text, _>(random_key)
        .bind::<diesel::sql_types::BigInt, _>(now)
        .get_result::<RandomRecordResult>(&mut conn)
        .await;

        match result {
            Ok(r) => Ok(Some(RandomRecord {
                value: r.random_value,
                device_id: r.device_id,
                created_at: r.created_at,
                expires_at: r.expires_at,
            })),
            Err(diesel::result::Error::NotFound) => Ok(None),
            Err(e) => Err(ProtocolError::InternalError(format!("Query failed: {}", e))),
        }
    }

    async fn delete_random(&self, random_key: &str) -> ProtocolResult<()> {
        use diesel_async::pg::AsyncPgConnection;
        use diesel_async::{AsyncConnection, RunQueryDsl};

        let mut conn = AsyncPgConnection::establish(&self.db_url)
            .await
            .map_err(|e| {
                ProtocolError::InternalError(format!("Database connection failed: {}", e))
            })?;

        diesel::sql_query("DELETE FROM randoms WHERE random_key = $1")
            .bind::<diesel::sql_types::Text, _>(random_key)
            .execute(&mut conn)
            .await
            .map_err(|e| ProtocolError::InternalError(format!("Delete failed: {}", e)))?;

        Ok(())
    }

    async fn cleanup_expired(&self) -> ProtocolResult<usize> {
        use diesel_async::pg::AsyncPgConnection;
        use diesel_async::{AsyncConnection, RunQueryDsl};

        let mut conn = AsyncPgConnection::establish(&self.db_url)
            .await
            .map_err(|e| {
                ProtocolError::InternalError(format!("Database connection failed: {}", e))
            })?;

        let now = crate::time::SystemTime::now()
            .duration_since(crate::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        // 删除过期的device_records
        let device_count = diesel::sql_query("DELETE FROM device_records WHERE expires_at <= $1")
            .bind::<diesel::sql_types::BigInt, _>(now)
            .execute(&mut conn)
            .await
            .map_err(|e| ProtocolError::InternalError(format!("Cleanup failed: {}", e)))?;

        // 删除过期的randoms
        let random_count = diesel::sql_query("DELETE FROM randoms WHERE expires_at <= $1")
            .bind::<diesel::sql_types::BigInt, _>(now)
            .execute(&mut conn)
            .await
            .map_err(|e| ProtocolError::InternalError(format!("Cleanup failed: {}", e)))?;

        Ok(device_count + random_count)
    }

    async fn clear_all(&self) -> ProtocolResult<()> {
        use diesel_async::pg::AsyncPgConnection;
        use diesel_async::{AsyncConnection, RunQueryDsl};

        let mut conn = AsyncPgConnection::establish(&self.db_url)
            .await
            .map_err(|e| {
                ProtocolError::InternalError(format!("Database connection failed: {}", e))
            })?;

        // 删除所有数据（注意外键约束）
        diesel::sql_query("DELETE FROM randoms")
            .execute(&mut conn)
            .await
            .ok();
        diesel::sql_query("DELETE FROM device_records")
            .execute(&mut conn)
            .await
            .ok();
        diesel::sql_query("DELETE FROM device_ids")
            .execute(&mut conn)
            .await
            .map_err(|e| ProtocolError::InternalError(format!("Clear failed: {}", e)))?;

        Ok(())
    }

    async fn get_stats(&self) -> ProtocolResult<StorageStats> {
        use diesel::sql_types::BigInt;
        use diesel_async::pg::AsyncPgConnection;
        use diesel_async::{AsyncConnection, RunQueryDsl};

        let mut conn = AsyncPgConnection::establish(&self.db_url)
            .await
            .map_err(|e| {
                ProtocolError::InternalError(format!("Database connection failed: {}", e))
            })?;

        #[derive(QueryableByName)]
        struct CountResult {
            #[diesel(sql_type = BigInt)]
            count: i64,
        }

        let device_count = diesel::sql_query("SELECT COUNT(*) as count FROM device_records")
            .get_result::<CountResult>(&mut conn)
            .await
            .map(|r| r.count as usize)
            .unwrap_or(0);

        let random_count = diesel::sql_query("SELECT COUNT(*) as count FROM randoms")
            .get_result::<CountResult>(&mut conn)
            .await
            .map(|r| r.count as usize)
            .unwrap_or(0);

        Ok(StorageStats {
            device_count,
            random_count,
        })
    }
}
