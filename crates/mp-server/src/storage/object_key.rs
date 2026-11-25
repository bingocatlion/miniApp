//! Canonical names for tenant-owned storage objects.

use super::StorageError;
use uuid::Uuid;

/// Maximum byte length of a storage object key.
pub(super) const MAX_OBJECT_KEY_BYTES: usize = 1_024;

/// A tenant-scoped object key for platform storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectKey(String);

impl ObjectKey {
    /// Builds the storage key of a package version.
    pub fn package(tenant_id: Uuid, miniapp_id: Uuid, version_id: Uuid) -> Self {
        Self(format!(
            "packages/{tenant_id}/{miniapp_id}/{version_id}.zip"
        ))
    }

    /// Parse a stored package key only when it belongs to the resolved tenant and miniapp.
    #[cfg(feature = "diesel-backend")]
    pub(crate) fn stored_package(key: &str, tenant_id: Uuid, miniapp_id: Uuid) -> Option<Self> {
        let (_, filename) = key.rsplit_once('/')?;
        let id = filename.strip_suffix(".zip")?;
        let canonical = Self::package(tenant_id, miniapp_id, Uuid::parse_str(id).ok()?);
        (canonical.as_str() == key).then_some(canonical)
    }

    /// Derive the web directory for an already validated package key.
    #[cfg(feature = "diesel-backend")]
    pub(crate) fn web_prefix(&self) -> Option<String> {
        self.0.strip_suffix(".zip").map(|key| format!("{key}/web/"))
    }

    /// Builds a key for one app-owned or user-owned file.
    pub fn user_file(
        tenant_id: Uuid,
        miniapp_id: Uuid,
        owner: &str,
        file_id: &str,
    ) -> Result<Self, StorageError> {
        if !valid_segment(owner) || !valid_segment(file_id) {
            return Err(StorageError::ValidationError(
                "invalid owner or file identifier".into(),
            ));
        }
        Self::from_portable(format!("files/{tenant_id}/{miniapp_id}/{owner}/{file_id}"))
    }

    /// Builds a key for a temporary export under a tenant's directory.
    pub fn export(tenant_id: Uuid, relative_name: &str) -> Result<Self, StorageError> {
        Self::from_portable(format!("tmp/{tenant_id}/{relative_name}"))
    }

    /// Validates the assembled key before it reaches any backend.
    fn from_portable(key: String) -> Result<Self, StorageError> {
        if !is_portable_object_key(&key) {
            return Err(StorageError::ValidationError(
                "invalid tenant object key".into(),
            ));
        }
        Ok(Self(key))
    }

    /// Returns the exact object-store key.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Checks the object-store byte limit and portable relative path segments.
pub(super) fn is_portable_object_key(key: &str) -> bool {
    key.len() <= MAX_OBJECT_KEY_BYTES && key.split('/').all(valid_segment)
}

/// Recognizes a portable object-key segment used by platform storage paths.
pub(super) fn valid_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies tenant placement and scope in all canonical object layouts.
    #[test]
    fn should_construct_keys_with_explicit_tenant_and_relative_names() {
        let tenant = Uuid::from_u128(1);
        let other = Uuid::from_u128(2);
        let miniapp = Uuid::from_u128(3);
        let version = Uuid::from_u128(4);
        let tenant_text = tenant.to_string();
        let miniapp_text = miniapp.to_string();
        let version_file = format!("{version}.zip");

        let package = ObjectKey::package(tenant, miniapp, version);
        assert_eq!(
            package.as_str(),
            ["packages", &tenant_text, &miniapp_text, &version_file].join("/")
        );
        assert_ne!(package, ObjectKey::package(other, miniapp, version));
        #[cfg(feature = "diesel-backend")]
        {
            assert_eq!(
                ObjectKey::stored_package(package.as_str(), tenant, miniapp),
                Some(package.clone())
            );
            assert!(ObjectKey::stored_package(package.as_str(), other, miniapp).is_none());
            assert!(ObjectKey::stored_package(package.as_str(), tenant, other).is_none());
            assert!(ObjectKey::stored_package(
                &format!("arbitrary/{}", package.as_str()),
                tenant,
                miniapp
            )
            .is_none());
            assert!(package.web_prefix().unwrap().ends_with("/web/"));
        }
        for owner in ["_app", "openid_file_owner"] {
            let key = ObjectKey::user_file(tenant, miniapp, owner, "file-47.png").unwrap();
            assert_eq!(
                key.as_str(),
                ["files", &tenant_text, &miniapp_text, owner, "file-47.png"].join("/")
            );
            assert_ne!(
                key,
                ObjectKey::user_file(other, miniapp, owner, "file-47.png").unwrap()
            );
        }
        let export = ObjectKey::export(tenant, "audit/daily.csv").unwrap();
        assert_eq!(
            export.as_str(),
            ["tmp", &tenant_text, "audit", "daily.csv"].join("/")
        );
        assert_ne!(export, ObjectKey::export(other, "audit/daily.csv").unwrap());

        assert!(matches!(
            ObjectKey::user_file(tenant, miniapp, "", "file-47.png"),
            Err(StorageError::ValidationError(_))
        ));
        assert!(matches!(
            ObjectKey::user_file(tenant, miniapp, "_app", "group/file-47.png"),
            Err(StorageError::ValidationError(_))
        ));
        assert!(matches!(
            ObjectKey::export(tenant, "audit//daily.csv"),
            Err(StorageError::ValidationError(_))
        ));
    }
}
