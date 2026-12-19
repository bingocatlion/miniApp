//! Storage directory layout: the single rule that turns `SdkConfig::storage_path` into the
//! concrete store locations.
//!
//! Decision (2026-10-28, D-SDK-FFI-01 in `BugFix-20261028-sdk-file-task-store-isolation.md`):
//! `storage_path` names a **directory** in every binding. For `storage_path = D` the SDK uses:
//!
//! | Store | Native path |
//! |---|---|
//! | messaging / app kv database | `D/messaging_storage.db` |
//! | updates database | `D/updates_storage.db` |
//! | file transfer / multipart / resource-task store | `D/messaging_storage.db.file_tasks.sqlite` |
//! | im-protocol client sidecar | `D/messaging_storage.db.im_protocol_client.sqlite` |
//! | p2p mailbox sidecar (feature `p2p`) | `D/messaging_storage.db.p2p.sqlite` |
//! | file cache | `D/file_cache/` |
//!
//! `":memory:"` is a sentinel, not a directory: every database stays a private in-memory SQLite
//! connection and the file cache uses the default system temp location.
//!
//! On wasm there is no file system, so `storage_path` is a database **name prefix** `P`: the
//! stores are `P` (messaging), `P_updates`, `P_file_tasks`, `P_p2p` and `P_im_protocol_client`
//! (see [`wasm_store_name`]).
//!
//! When `storage_path` is `None` the documented CWD-relative defaults of each binding are kept
//! (`./messaging_storage.db`, ...); this module does not change them.
//!
//! ```
//! use mp_sdk_core::storage_layout::StorageLayout;
//!
//! let layout = StorageLayout::parse(Some("/data/app/sdk")).unwrap().unwrap();
//! assert_eq!(layout.messaging_db_path(), "/data/app/sdk/messaging_storage.db");
//! assert_eq!(layout.updates_db_path(), "/data/app/sdk/updates_storage.db");
//! // A pre-2026-10-28 database file path is rejected with a clear error.
//! let err = StorageLayout::parse(Some("/data/app/updates.sqlite")).unwrap_err();
//! assert!(err.to_string().contains("storage_path must be a directory"));
//! ```

use crate::error::{SdkError, SdkResult};
use std::path::{Path, PathBuf};

/// Sentinel that means "private, process-local, non-persistent database".
pub const IN_MEMORY_STORAGE_PATH: &str = ":memory:";
/// File name of the messaging / app kv database inside the storage directory.
pub const MESSAGING_DB_FILE_NAME: &str = "messaging_storage.db";
/// File name of the updates database inside the storage directory.
pub const UPDATES_DB_FILE_NAME: &str = "updates_storage.db";
/// Directory name of the file cache inside the storage directory.
pub const FILE_CACHE_DIR_NAME: &str = "file_cache";
/// Sidecar suffix of the SQLite file-task store, appended to the messaging database path.
pub const FILE_TASKS_SQLITE_SUFFIX: &str = ".file_tasks.sqlite";
/// Sidecar suffix of the SQLite p2p mailbox store, appended to the messaging database path.
pub const P2P_SQLITE_SUFFIX: &str = ".p2p.sqlite";
/// Sidecar suffix of the im-protocol client store, appended to the messaging database path.
pub const IM_PROTOCOL_SQLITE_SUFFIX: &str = ".im_protocol_client.sqlite";

/// File extensions that identify a database *file*: a `storage_path` ending in one of these is
/// almost certainly a pre-2026-10-28 file path and is rejected instead of becoming a directory.
const DATABASE_FILE_EXTENSIONS: [&str; 5] = ["db", "sqlite", "sqlite3", "redb", "db3"];

/// Resolved meaning of a configured `storage_path`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorageLayout {
    /// `":memory:"`: every database is a private in-memory connection.
    InMemory,
    /// A storage directory `D` that holds every SDK store.
    Directory(PathBuf),
}

impl StorageLayout {
    /// Parses a configured `storage_path` without touching the file system.
    ///
    /// Returns `Ok(None)` for `None` (callers keep their documented defaults), `InMemory` for
    /// `":memory:"` and `Directory(D)` otherwise. An empty value, or (native only) a value whose
    /// last component has a database file extension (`.db`, `.sqlite`, ...), is a
    /// `ConfigurationError` that says `storage_path must be a directory`.
    pub fn parse(storage_path: Option<&str>) -> SdkResult<Option<Self>> {
        let Some(raw) = storage_path else {
            tracing::debug!("storage_layout.parse: storage_path unset, using binding defaults");
            return Ok(None);
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(SdkError::config(
                "storage_path must be a directory, got an empty value",
            ));
        }
        if trimmed == IN_MEMORY_STORAGE_PATH {
            tracing::debug!("storage_layout.parse: in-memory storage");
            return Ok(Some(Self::InMemory));
        }
        let path = PathBuf::from(trimmed);
        // Native only: on wasm the value is a database name prefix, where names such as
        // `app.db` are legitimate and existing browser data must keep opening.
        if cfg!(not(target_arch = "wasm32")) && has_database_file_extension(&path) {
            return Err(SdkError::config(format!(
                "storage_path must be a directory, got database file path '{trimmed}'; since \
                 2026-10-28 pass the directory that should hold {MESSAGING_DB_FILE_NAME}, \
                 {UPDATES_DB_FILE_NAME} and {FILE_CACHE_DIR_NAME}/"
            )));
        }
        tracing::debug!(storage_dir = %path.display(), "storage_layout.parse: directory layout");
        Ok(Some(Self::Directory(path)))
    }

    /// Path of the messaging / app kv database (`D/messaging_storage.db` or `":memory:"`).
    pub fn messaging_db_path(&self) -> String {
        match self {
            Self::InMemory => IN_MEMORY_STORAGE_PATH.to_string(),
            Self::Directory(dir) => path_string(&dir.join(MESSAGING_DB_FILE_NAME)),
        }
    }

    /// Path of the updates database (`D/updates_storage.db` or `":memory:"`).
    pub fn updates_db_path(&self) -> String {
        match self {
            Self::InMemory => IN_MEMORY_STORAGE_PATH.to_string(),
            Self::Directory(dir) => path_string(&dir.join(UPDATES_DB_FILE_NAME)),
        }
    }

    /// Path of the SQLite file-task store (sidecar of the messaging database).
    pub fn file_task_db_path(&self) -> String {
        sidecar_path(&self.messaging_db_path(), FILE_TASKS_SQLITE_SUFFIX)
    }

    /// Path of the SQLite p2p mailbox store (sidecar of the messaging database).
    pub fn p2p_db_path(&self) -> String {
        sidecar_path(&self.messaging_db_path(), P2P_SQLITE_SUFFIX)
    }

    /// Root handed to the `FileManager`, which keeps its cache in `<root>/file_cache/`.
    ///
    /// `None` for `InMemory`: the file cache then uses the default system temp location instead
    /// of a CWD-relative directory literally named `":memory:"`.
    pub fn file_cache_root(&self) -> Option<String> {
        match self {
            Self::InMemory => None,
            Self::Directory(dir) => Some(path_string(dir)),
        }
    }

    /// The file cache directory `D/file_cache/` (`None` for `InMemory`).
    pub fn file_cache_dir(&self) -> Option<PathBuf> {
        match self {
            Self::InMemory => None,
            Self::Directory(dir) => Some(dir.join(FILE_CACHE_DIR_NAME)),
        }
    }

    /// Creates the storage directory if it is missing (native only; no-op for `InMemory`).
    ///
    /// Fails with a `ConfigurationError` saying `storage_path must be a directory` when the path
    /// exists and is not a directory (for example an existing database file from an older app),
    /// and with a `FileOperationError` when the directory cannot be created.
    pub fn prepare(&self) -> SdkResult<()> {
        let Self::Directory(dir) = self else {
            return Ok(());
        };
        if dir.exists() && !dir.is_dir() {
            return Err(SdkError::config(format!(
                "storage_path must be a directory, but '{}' is an existing file; since 2026-10-28 \
                 pass the directory that should hold {MESSAGING_DB_FILE_NAME}, \
                 {UPDATES_DB_FILE_NAME} and {FILE_CACHE_DIR_NAME}/",
                dir.display()
            )));
        }
        std::fs::create_dir_all(dir).map_err(|err| {
            SdkError::file_operation(format!(
                "failed to create storage directory '{}': {err}",
                dir.display()
            ))
        })?;
        tracing::debug!(storage_dir = %dir.display(), "storage_layout.prepare: directory ready");
        Ok(())
    }

    /// SDK-owned entries currently present in the storage directory: the databases (with any
    /// SQLite `-wal`/`-shm`/sidecar files) and `file_cache/`. Host files in the same directory
    /// are never listed, so callers can clear or measure SDK data without touching them.
    pub fn sdk_owned_entries(&self) -> Vec<PathBuf> {
        let Self::Directory(dir) = self else {
            return Vec::new();
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut owned: Vec<PathBuf> = entries
            .flatten()
            .filter(|entry| is_sdk_owned_entry_name(&entry.file_name().to_string_lossy()))
            .map(|entry| entry.path())
            .collect();
        owned.sort();
        owned
    }
}

/// Appends a sidecar suffix to a database path; the `":memory:"` sentinel is returned unchanged
/// (`":memory:.file_tasks.sqlite"` would be a real CWD file shared by the whole process).
pub fn sidecar_path(base_path: &str, suffix: &str) -> String {
    if base_path == IN_MEMORY_STORAGE_PATH {
        return IN_MEMORY_STORAGE_PATH.to_string();
    }
    format!("{base_path}{suffix}")
}

/// Wasm store name for a `storage_path` prefix: `""` selects the messaging store (`prefix`),
/// any other store suffix gives `prefix_suffix` (for example `P_updates`).
pub fn wasm_store_name(prefix: &str, store_suffix: &str) -> String {
    if store_suffix.is_empty() {
        return prefix.to_string();
    }
    format!("{prefix}_{store_suffix}")
}

/// True when an entry name in the storage directory belongs to the SDK.
fn is_sdk_owned_entry_name(name: &str) -> bool {
    name == FILE_CACHE_DIR_NAME
        || name.starts_with(MESSAGING_DB_FILE_NAME)
        || name.starts_with(UPDATES_DB_FILE_NAME)
}

/// True when the last path component has a database file extension.
fn has_database_file_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| {
            DATABASE_FILE_EXTENSIONS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
        .unwrap_or(false)
}

/// Lossy UTF-8 rendering of a path for the string-typed storage backends.
fn path_string(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir_layout(dir: &str) -> StorageLayout {
        StorageLayout::parse(Some(dir))
            .expect("directory parses")
            .expect("some layout")
    }

    #[test]
    fn test_directory_layout_derives_every_store_inside_the_directory() {
        let layout = dir_layout("/data/app/sdk");
        assert_eq!(
            layout,
            StorageLayout::Directory(PathBuf::from("/data/app/sdk"))
        );
        assert_eq!(
            layout.messaging_db_path(),
            "/data/app/sdk/messaging_storage.db"
        );
        assert_eq!(layout.updates_db_path(), "/data/app/sdk/updates_storage.db");
        assert_eq!(
            layout.file_task_db_path(),
            "/data/app/sdk/messaging_storage.db.file_tasks.sqlite"
        );
        assert_eq!(
            layout.p2p_db_path(),
            "/data/app/sdk/messaging_storage.db.p2p.sqlite"
        );
        assert_eq!(layout.file_cache_root().as_deref(), Some("/data/app/sdk"));
        assert_eq!(
            layout.file_cache_dir(),
            Some(PathBuf::from("/data/app/sdk/file_cache"))
        );
    }

    #[test]
    fn test_relative_directory_and_surrounding_whitespace() {
        let layout = dir_layout("  ./storage  ");
        assert_eq!(layout.messaging_db_path(), "./storage/messaging_storage.db");
        assert_eq!(layout.updates_db_path(), "./storage/updates_storage.db");
    }

    #[test]
    fn test_unset_storage_path_keeps_binding_defaults() {
        assert_eq!(StorageLayout::parse(None).unwrap(), None);
    }

    #[test]
    fn test_in_memory_sentinel_is_never_joined_or_suffixed() {
        let layout = dir_layout(":memory:");
        assert_eq!(layout, StorageLayout::InMemory);
        assert_eq!(layout.messaging_db_path(), ":memory:");
        assert_eq!(layout.updates_db_path(), ":memory:");
        assert_eq!(layout.file_task_db_path(), ":memory:");
        assert_eq!(layout.p2p_db_path(), ":memory:");
        assert_eq!(layout.file_cache_root(), None);
        assert_eq!(layout.file_cache_dir(), None);
        layout.prepare().expect("in-memory prepare is a no-op");
        assert!(layout.sdk_owned_entries().is_empty());
    }

    #[test]
    fn test_empty_storage_path_is_rejected() {
        for value in ["", "   "] {
            let err = StorageLayout::parse(Some(value)).expect_err("empty must fail");
            assert!(matches!(
                err,
                crate::SdkError {
                    diagnostic: crate::SdkErrorKind::ConfigurationError(_),
                    ..
                }
            ));
            assert!(err.to_string().contains("storage_path must be a directory"));
        }
    }

    #[test]
    fn test_database_file_name_is_rejected_with_clear_error() {
        for value in [
            "/var/mobile/Documents/updates.db",
            "./messaging_storage.db",
            "C:/data/app.SQLite",
            "store.sqlite3",
            "x/state.redb",
            "y/old.db3",
        ] {
            let err = StorageLayout::parse(Some(value)).expect_err(value);
            assert!(
                matches!(
                    err,
                    crate::SdkError {
                        diagnostic: crate::SdkErrorKind::ConfigurationError(_),
                        ..
                    }
                ),
                "{value}: {err:?}"
            );
            let message = err.to_string();
            assert!(
                message.contains("storage_path must be a directory"),
                "{value}: {message}"
            );
            assert!(message.contains(value.trim()), "{value}: {message}");
        }
    }

    #[test]
    fn test_directory_names_with_dots_are_accepted() {
        for value in ["/data/com.example.app", "./sdk.v2", "/tmp/db"] {
            assert!(matches!(
                StorageLayout::parse(Some(value)).unwrap(),
                Some(StorageLayout::Directory(_))
            ));
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_prepare_creates_missing_directory_recursively() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("a").join("b");
        let layout = StorageLayout::Directory(dir.clone());
        layout.prepare().expect("create missing dir");
        assert!(dir.is_dir());
        layout.prepare().expect("prepare is idempotent");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_prepare_rejects_existing_file_with_clear_error() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("legacy-storage");
        std::fs::write(&file, b"SQLite format 3").unwrap();
        let err = StorageLayout::Directory(file.clone())
            .prepare()
            .expect_err("existing file must be rejected");
        assert!(matches!(
            err,
            crate::SdkError {
                diagnostic: crate::SdkErrorKind::ConfigurationError(_),
                ..
            }
        ));
        let message = err.to_string();
        assert!(
            message.contains("storage_path must be a directory"),
            "{message}"
        );
        assert!(message.contains("is an existing file"), "{message}");
        assert!(file.is_file(), "the existing file is left untouched");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_sdk_owned_entries_lists_only_sdk_stores() {
        let root = tempfile::tempdir().unwrap();
        let layout = StorageLayout::Directory(root.path().to_path_buf());
        for name in [
            "messaging_storage.db",
            "messaging_storage.db-wal",
            "messaging_storage.db.file_tasks.sqlite",
            "updates_storage.db",
            "host-notes.txt",
        ] {
            std::fs::write(root.path().join(name), b"x").unwrap();
        }
        std::fs::create_dir(root.path().join("file_cache")).unwrap();
        std::fs::create_dir(root.path().join("host-dir")).unwrap();
        let names: Vec<String> = layout
            .sdk_owned_entries()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert_eq!(
            names,
            vec![
                "file_cache",
                "messaging_storage.db",
                "messaging_storage.db-wal",
                "messaging_storage.db.file_tasks.sqlite",
                "updates_storage.db",
            ]
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn test_sdk_owned_entries_of_missing_directory_is_empty() {
        let root = tempfile::tempdir().unwrap();
        let layout = StorageLayout::Directory(root.path().join("missing"));
        assert!(layout.sdk_owned_entries().is_empty());
    }

    #[test]
    fn test_sidecar_path_keeps_in_memory_sentinel() {
        assert_eq!(sidecar_path(":memory:", ".updates.sqlite"), ":memory:");
        assert_eq!(sidecar_path("/d/m.db", ".p2p.sqlite"), "/d/m.db.p2p.sqlite");
    }

    #[test]
    fn test_wasm_store_name_maps_directory_to_name_prefix() {
        assert_eq!(wasm_store_name("tenant_a", ""), "tenant_a");
        assert_eq!(wasm_store_name("tenant_a", "updates"), "tenant_a_updates");
        assert_eq!(
            wasm_store_name("tenant_a", "file_tasks"),
            "tenant_a_file_tasks"
        );
    }
}
