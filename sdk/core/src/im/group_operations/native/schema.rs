//! Transactional upgrades of the native group-operation queue.

use super::{storage_error, unavailable};
use crate::SdkResult;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

const SCHEMA_VERSION: i64 = 2;

/// Upgrades all earlier group queues while preserving their FIFO order, requests and receipts.
pub(super) fn migrate(db: &mut Connection) -> SdkResult<()> {
    let schema = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage_error)?;
    schema
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS im_group_operations_schema (
                singleton INTEGER PRIMARY KEY CHECK(singleton=1), version INTEGER NOT NULL
            );",
        )
        .map_err(storage_error)?;
    let version: Option<i64> = schema
        .query_row(
            "SELECT version FROM im_group_operations_schema WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage_error)?;
    let (exists, has_kind): (bool, bool) = schema
        .query_row(
            "SELECT count(*) > 0, COALESCE(MAX(name='kind'), 0)
             FROM pragma_table_info('im_group_operations')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(storage_error)?;
    if let Some(version) = version {
        if !has_kind || !(1..=SCHEMA_VERSION).contains(&version) {
            return Err(unavailable());
        }
        if version == SCHEMA_VERSION {
            return schema.commit().map_err(storage_error);
        }
    }
    if exists {
        schema
            .execute_batch("ALTER TABLE im_group_operations RENAME TO im_group_operations_legacy;")
            .map_err(storage_error)?;
    }
    schema
        .execute_batch(
            "CREATE TABLE im_group_operations (
                enqueue_order INTEGER PRIMARY KEY,
                scope TEXT NOT NULL, operation_id TEXT NOT NULL, request BLOB NOT NULL,
                result BLOB, rejection INTEGER,
                kind INTEGER NOT NULL DEFAULT 0 CHECK(kind IN (0,1,2,3)),
                UNIQUE(scope,operation_id), CHECK(result IS NULL OR rejection IS NULL)
            );",
        )
        .map_err(storage_error)?;
    if exists {
        let stored_kind = if has_kind { "kind" } else { "0" };
        schema
            .execute_batch(&format!(
                "INSERT INTO im_group_operations(enqueue_order,scope,operation_id,request,result,rejection,kind)
                 SELECT enqueue_order,scope,operation_id,request,result,rejection,{stored_kind}
                 FROM im_group_operations_legacy;
                 DROP TABLE im_group_operations_legacy;"
            ))
            .map_err(storage_error)?;
    }
    schema
        .execute_batch(
            "CREATE INDEX im_pending_group_operations ON im_group_operations(scope,enqueue_order)
                WHERE result IS NULL AND rejection IS NULL;",
        )
        .map_err(storage_error)?;
    schema
        .execute(
            "INSERT INTO im_group_operations_schema(singleton,version) VALUES (1,?1)
             ON CONFLICT(singleton) DO UPDATE SET version=excluded.version",
            [SCHEMA_VERSION],
        )
        .map_err(storage_error)?;
    schema.commit().map_err(storage_error)
}
