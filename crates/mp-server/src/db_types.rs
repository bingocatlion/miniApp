//! Diesel SQL type adapters for non-PostgreSQL backends.

use chrono::{DateTime, Utc};
use uuid::Uuid;

pub(crate) fn as_db_uuid(value: Uuid) -> Uuid {
    value
}

pub(crate) fn as_db_time(value: DateTime<Utc>) -> DateTime<Utc> {
    value
}
