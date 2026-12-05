//! Canonical identifiers for application-owned SDK data.

use std::path::{Path, PathBuf};

use mp_kernel::ids::PublicIdKind;

use crate::{SdkError, SdkResult};

pub(crate) const APP_KV_PREFIX: &str = "appkv::v1";

/// A platform application namespace.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct AppNamespace {
    app_id: String,
}

impl AppNamespace {
    /// Create a scope from a resolved, canonical platform application ID.
    pub fn new(app_id: &str) -> SdkResult<Self> {
        if PublicIdKind::MiniApp.decode(app_id).is_none() {
            return Err(SdkError::InvalidInput(
                "expected a canonical mini-app ID".into(),
            ));
        }
        Ok(Self {
            app_id: app_id.to_owned(),
        })
    }

    /// The canonical application ID used for this scope.
    pub fn app_id(&self) -> &str {
        &self.app_id
    }

    /// The prefix used for application KV records.
    pub fn kv_prefix(&self) -> String {
        format!("{APP_KV_PREFIX}::{}::", self.app_id)
    }

    /// The application directory within the instance storage root.
    pub fn file_dir(&self, root: &Path) -> PathBuf {
        root.join(&self.app_id)
    }

    /// Resolves a named application database without accepting directory or file symlinks.
    #[cfg(all(
        not(target_arch = "wasm32"),
        feature = "updates",
        any(feature = "file", feature = "im", feature = "store")
    ))]
    pub(crate) fn prepare_database_path(
        &self,
        root: &Path,
        name: &str,
    ) -> std::io::Result<PathBuf> {
        use std::io::{Error, ErrorKind};
        let directory = self.file_dir(root);
        std::fs::create_dir_all(&directory)?;
        if directory.canonicalize()? != directory {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "invalid application directory",
            ));
        }
        let path = directory.join(name);
        match path.symlink_metadata() {
            Ok(metadata) if metadata.is_file() => Ok(path),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(path),
            Err(error) => Err(error),
            _ => Err(Error::new(
                ErrorKind::PermissionDenied,
                "invalid application database",
            )),
        }
    }

    /// The local application scope for IM data.
    pub fn im_scope(&self) -> String {
        format!("im::{}", self.app_id)
    }

    /// The storage key for the application's credentials.
    pub fn token_key(&self) -> String {
        format!("tok::{}", self.app_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An alias or malformed reference cannot become a path or a storage key.
    #[test]
    fn should_build_scopes_from_canonical_application_ids_only() {
        let app_id = "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ";
        let root = Path::new("first");
        let namespace = AppNamespace::new(app_id).unwrap();
        assert_eq!(namespace.kv_prefix(), format!("appkv::v1::{app_id}::"));
        assert_eq!(namespace.file_dir(root), root.join(app_id));
        assert_eq!(namespace.im_scope(), format!("im::{app_id}"));
        assert_eq!(namespace.token_key(), format!("tok::{app_id}"));
        for invalid in [
            "../another",
            "alias_1",
            "mp_usr_01K99YKXYVF3ER0CQ2VP4SH0ZZ",
            "mp_app_80000000000000000000000000",
            "mp_app_01k99ykxyvf3er0cq2vp4sh0zz",
            "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ::x",
        ] {
            assert!(AppNamespace::new(invalid).is_err());
        }
    }

    /// An application database must remain in its own canonical directory.
    #[cfg(all(
        unix,
        not(target_arch = "wasm32"),
        feature = "updates",
        any(feature = "file", feature = "im", feature = "store")
    ))]
    #[test]
    fn should_reject_an_application_database_outside_its_directory() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let app = AppNamespace::new("mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ").unwrap();
        let outside = tempfile::tempdir().unwrap();
        let external = outside.path().join("unowned.sqlite3");
        std::fs::write(&external, b"intact").unwrap();

        let directory = app.file_dir(&root);
        std::os::unix::fs::symlink(outside.path(), &directory).unwrap();
        assert!(app.prepare_database_path(&root, "app-kv.sqlite3").is_err());
        std::fs::remove_file(&directory).unwrap();

        let path = app.prepare_database_path(&root, "app-kv.sqlite3").unwrap();
        std::os::unix::fs::symlink(&external, &path).unwrap();
        assert!(app.prepare_database_path(&root, "app-kv.sqlite3").is_err());
        assert_eq!(std::fs::read(&external).unwrap(), b"intact");
    }
}
