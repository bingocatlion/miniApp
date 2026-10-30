//! Optimistic concurrency on `revision bigint` (`api-conventions.md` §4).
//!
//! Update requests carry `expected_revision`; a mismatch returns `RevisionConflict` (3901) with
//! `details.current_revision` and nothing is written.

use crate::errors::{ErrorCode, JsonApiError};

/// 3901 error carrying the stored revision.
pub fn revision_conflict(current_revision: i64) -> JsonApiError {
    JsonApiError::new(ErrorCode::RevisionConflict)
        .with_details(serde_json::json!({ "current_revision": current_revision }))
}

/// Checks `expected` against the stored `current` revision.
pub fn check_revision(expected: i64, current: i64) -> Result<(), JsonApiError> {
    if expected == current {
        Ok(())
    } else {
        tracing::debug!(expected, current, "revision conflict");
        Err(revision_conflict(current))
    }
}

/// Runs `write` only when `expected` matches `current`; returns its result.
///
/// For row updates prefer a conditional `UPDATE … WHERE revision = $expected` and call
/// [`conflict_after_update`] with the affected row count, so the check and the write are atomic.
pub fn write_if_current<T, E>(
    expected: i64,
    current: i64,
    write: impl FnOnce() -> Result<T, E>,
) -> Result<T, RevisionWriteError<E>> {
    check_revision(expected, current).map_err(RevisionWriteError::Conflict)?;
    write().map_err(RevisionWriteError::Write)
}

/// Maps the affected-row count of a conditional update: 0 rows means another writer won.
///
/// `load_current` reads the stored revision for the error details; it runs only on conflict.
pub fn conflict_after_update<E>(
    affected_rows: usize,
    load_current: impl FnOnce() -> Result<i64, E>,
) -> Result<(), RevisionWriteError<E>> {
    if affected_rows > 0 {
        return Ok(());
    }
    let current = load_current().map_err(RevisionWriteError::Write)?;
    Err(RevisionWriteError::Conflict(revision_conflict(current)))
}

/// Failure of a revision-guarded write.
#[derive(Debug)]
pub enum RevisionWriteError<E> {
    /// Revision mismatch (3901); nothing was written.
    Conflict(JsonApiError),
    /// The write or the revision lookup itself failed.
    Write(E),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_revision_accepts_match() {
        assert!(check_revision(7, 7).is_ok());
    }

    #[test]
    fn conflict_after_update_passes_when_rows_changed() {
        let r: Result<(), RevisionWriteError<()>> =
            conflict_after_update(1, || panic!("must not load"));
        assert!(r.is_ok());
    }

    #[test]
    fn conflict_after_update_reports_current_revision() {
        let r: Result<(), RevisionWriteError<()>> = conflict_after_update(0, || Ok(9));
        match r {
            Err(RevisionWriteError::Conflict(e)) => {
                assert_eq!(e.code, ErrorCode::RevisionConflict);
                assert_eq!(e.details.unwrap()["current_revision"], 9);
            }
            other => panic!("expected conflict, got {other:?}"),
        }
    }

    #[test]
    fn write_error_passes_through() {
        let r = write_if_current(3, 3, || Err::<(), _>("disk full"));
        assert!(matches!(r, Err(RevisionWriteError::Write("disk full"))));
    }
}
