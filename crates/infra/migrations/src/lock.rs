//! `migrations.lock.json` hash gate: every embedded file must carry exactly its locked sha256, every embedded file must
//! be locked and every locked file must be embedded.

use serde::Deserialize;

/// Why the gate refused to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockError {
    /// The lock file is not valid JSON or has no `files` object.
    BadLock(String),
    /// An embedded file's sha256 differs from the lock (a locked migration was edited).
    Changed(String),
    /// An embedded file has no lock entry (a new migration was not locked).
    Unlocked(String),
    /// A locked file is not embedded (a locked migration was deleted or renamed).
    Missing(String),
}

#[derive(Deserialize)]
struct LockFile {
    files: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    irreversible: Vec<String>,
}

/// The `irreversible` list of the lock (`<set>/<dir>` of migrations without down.sql).
pub fn irreversible(lock_json: &str) -> Result<Vec<String>, LockError> {
    serde_json::from_str::<LockFile>(lock_json)
        .map(|l| l.irreversible)
        .map_err(|e| LockError::BadLock(e.to_string()))
}

/// Verifies `files` against `lock_json`; returns the number of verified files.
pub fn verify(files: &[(&str, &[u8])], lock_json: &str) -> Result<usize, LockError> {
    use sha2::{Digest, Sha256};
    let lock: LockFile =
        serde_json::from_str(lock_json).map_err(|e| LockError::BadLock(e.to_string()))?;
    for (name, bytes) in files {
        match lock.files.get(*name) {
            None => return Err(LockError::Unlocked((*name).to_string())),
            Some(want) if *want != hex::encode(Sha256::digest(bytes)) => {
                return Err(LockError::Changed((*name).to_string()))
            }
            Some(_) => {}
        }
    }
    if let Some(missing) = lock
        .files
        .keys()
        .find(|k| !files.iter().any(|(n, _)| n == k))
    {
        return Err(LockError::Missing(missing.clone()));
    }
    tracing::debug!(files = files.len(), "migrations.lock.json gate passed");
    Ok(files.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn sha(b: &[u8]) -> String {
        hex::encode(Sha256::digest(b))
    }

    fn lock(entries: &[(&str, &[u8])]) -> String {
        let files: serde_json::Map<String, serde_json::Value> = entries
            .iter()
            .map(|(n, b)| (n.to_string(), sha(b).into()))
            .collect();
        serde_json::json!({"files": files, "irreversible": []}).to_string()
    }

    #[test]
    fn should_pass_and_count_files_when_every_hash_matches() {
        let files: [(&str, &[u8]); 2] = [("a/up.sql", b"create"), ("a/down.sql", b"drop")];
        assert_eq!(verify(&files, &lock(&files)), Ok(2));
    }

    #[test]
    fn should_name_the_changed_file_when_a_locked_migration_was_edited() {
        let files: [(&str, &[u8]); 2] = [("a/up.sql", b"create"), ("b/up.sql", b"alter")];
        let l = lock(&[("a/up.sql", b"create"), ("b/up.sql", b"alter table x")]);
        assert_eq!(
            verify(&files, &l),
            Err(LockError::Changed("b/up.sql".into()))
        );
    }

    #[test]
    fn should_refuse_an_unlocked_new_file_and_a_missing_locked_file() {
        let files: [(&str, &[u8]); 2] = [("a/up.sql", b"create"), ("c/up.sql", b"new")];
        assert_eq!(
            verify(&files, &lock(&[("a/up.sql", b"create")])),
            Err(LockError::Unlocked("c/up.sql".into()))
        );
        let only_a: [(&str, &[u8]); 1] = [("a/up.sql", b"create")];
        assert_eq!(
            verify(
                &only_a,
                &lock(&[("a/up.sql", b"create"), ("b/up.sql", b"x")])
            ),
            Err(LockError::Missing("b/up.sql".into()))
        );
    }

    #[test]
    fn should_reject_a_lock_without_files() {
        assert!(matches!(verify(&[], "{}"), Err(LockError::BadLock(_))));
        assert!(matches!(
            verify(&[], "not json"),
            Err(LockError::BadLock(_))
        ));
    }
}
