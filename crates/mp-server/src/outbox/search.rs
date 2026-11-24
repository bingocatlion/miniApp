//! Search projection intents with generations issued by PostgreSQL.

use super::{insert_search_outbox, PostgresOutboxWriter, TenantTxConn};
use crate::repository::RepositoryError;
pub use crate::search_index::IndexKind;
use uuid::Uuid;

/// Operation the search projection worker applies to the current document.
#[derive(Clone, Copy)]
pub enum SearchOp {
    Upsert,
    Delete,
}

/// Writes a search projection intent inside the caller's tenant transaction.
pub trait SearchOutboxWriter {
    /// Queues an intent whose version is allocated by the database.
    fn enqueue(
        &self,
        tx: &mut TenantTxConn<'_>,
        index: IndexKind,
        doc_id: Uuid,
        op: SearchOp,
    ) -> Result<(), RepositoryError>;
}

impl SearchOutboxWriter for PostgresOutboxWriter {
    /// Queues only the document reference so the worker can read the latest state.
    fn enqueue(
        &self,
        tx: &mut TenantTxConn<'_>,
        index: IndexKind,
        doc_id: Uuid,
        op: SearchOp,
    ) -> Result<(), RepositoryError> {
        let op = match op {
            SearchOp::Upsert => "upsert",
            SearchOp::Delete => "delete",
        };
        insert_search_outbox(tx, index.as_str(), &doc_id.to_string(), op, None, None)
    }
}
