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
}
