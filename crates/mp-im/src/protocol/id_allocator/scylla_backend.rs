//! ScyllaDB per-application protocol range allocation.

use scylla::{
    client::session::Session,
    response::query_result::QueryResult,
    value::{CqlValue, Row},
};

use super::{
    ProtocolIdAllocationError, ALLOCATOR_RANGES, MAX_ALLOCATE_RETRIES, PEER_TYPE_USER, USER_MAX_ID,
    USER_MIN_ID,
};

/// Reads the conditional write result independently of the driver's returned row shape.
fn lwt_applied(result: QueryResult) -> Result<bool, ProtocolIdAllocationError> {
    let rows = result
        .into_rows_result()
        .map_err(|error| ProtocolIdAllocationError::Query(error.to_string()))?;
    let row = rows
        .maybe_first_row::<Row>()
        .map_err(|error| ProtocolIdAllocationError::Query(error.to_string()))?
        .ok_or_else(|| {
            ProtocolIdAllocationError::Query("Scylla allocator LWT returned no row".into())
        })?;
    match row.columns.first() {
        Some(Some(CqlValue::Boolean(applied))) => Ok(*applied),
        _ => Err(ProtocolIdAllocationError::Query(
            "Scylla allocator LWT did not contain [applied]".into(),
        )),
    }
}

/// Seeds missing ranges in the session's configured keyspace.
pub(super) async fn ensure_schema(
    session: &Session,
    app_id: i64,
) -> Result<(), ProtocolIdAllocationError> {
    session
        .query_unpaged(
            "CREATE TABLE IF NOT EXISTS protocol_id_allocators (\
                app_id bigint,\
                peer_type text,\
                next_id bigint,\
                min_id bigint,\
                max_id bigint,\
                PRIMARY KEY (app_id, peer_type)\
            )",
            &[],
        )
        .await
        .map_err(|error| ProtocolIdAllocationError::Query(error.to_string()))?;
    for (peer_type, min_id, max_id) in ALLOCATOR_RANGES {
        session
            .query_unpaged(
                "INSERT INTO protocol_id_allocators (app_id, peer_type, next_id, min_id, max_id) \
                 VALUES (?, ?, ?, ?, ?) IF NOT EXISTS",
                (app_id, peer_type, min_id, min_id, max_id),
            )
            .await
            .map_err(|error| ProtocolIdAllocationError::Query(error.to_string()))?;
    }
    Ok(())
}

/// Reserves an ID with ScyllaDB's conditional update.
pub(super) async fn allocate_user_id(
    session: &Session,
    app_id: i64,
) -> Result<i64, ProtocolIdAllocationError> {
    ensure_schema(session, app_id).await?;
    for _ in 0..MAX_ALLOCATE_RETRIES {
        let result = session
            .query_unpaged(
                "SELECT next_id, min_id, max_id FROM protocol_id_allocators \
                 WHERE app_id = ? AND peer_type = ?",
                (app_id, PEER_TYPE_USER),
            )
            .await
            .map_err(|error| ProtocolIdAllocationError::Query(error.to_string()))?;
        let rows = result
            .into_rows_result()
            .map_err(|error| ProtocolIdAllocationError::Query(error.to_string()))?;
        let (next_id, min_id, max_id) = rows
            .maybe_first_row::<(i64, i64, i64)>()
            .map_err(|error| ProtocolIdAllocationError::Query(error.to_string()))?
            .ok_or_else(|| {
                ProtocolIdAllocationError::Internal("Scylla allocator row disappeared".into())
            })?;
        if min_id != USER_MIN_ID || max_id != USER_MAX_ID {
            return Err(ProtocolIdAllocationError::Validation(
                "Scylla user allocator has invalid configured range".into(),
            ));
        }
        if !(USER_MIN_ID..=USER_MAX_ID).contains(&next_id) {
            return Err(ProtocolIdAllocationError::Validation(format!(
                "user id allocator exhausted: next_id={next_id} range=[{USER_MIN_ID}, {USER_MAX_ID}]"
            )));
        }
        let applied = lwt_applied(
            session
                .query_unpaged(
                    "UPDATE protocol_id_allocators SET next_id = ? \
                     WHERE app_id = ? AND peer_type = ? IF next_id = ?",
                    (next_id + 1, app_id, PEER_TYPE_USER, next_id),
                )
                .await
                .map_err(|error| ProtocolIdAllocationError::Query(error.to_string()))?,
        )?;
        if applied {
            return Ok(next_id);
        }
    }
    Err(ProtocolIdAllocationError::Internal(
        "failed to allocate Scylla protocol user id after retries".into(),
    ))
}
