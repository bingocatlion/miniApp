//! Native virtual file mapping for trusted platform hosts.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use mp_sdk_core::{
    app_session::VirtualPathResolver as CoreResolver, SdkError as CoreError, SdkResult,
};

use crate::{error::FfiResult, SdkError};

use super::{AppSession, HostFoundation, MpSdkBuilder};

/// Host callback for the Dimina routes and sandbox of a named application.
pub trait VirtualPathResolver: Send + Sync {
    /// Returns the existing sandbox directory named after the app ID.
    fn sandbox_root(&self, app_id: String) -> FfiResult<String>;

    /// Maps this virtual route to an existing path in the named sandbox.
    fn resolve(&self, app_id: String, virtual_path: String) -> FfiResult<String>;

    /// Maps this canonical file in the named sandbox back to the Dimina route.
    fn to_virtual(&self, app_id: String, real_path: String) -> FfiResult<String>;
}

pub(super) struct NativeVirtualPathResolver(Arc<dyn VirtualPathResolver>);

impl CoreResolver for NativeVirtualPathResolver {
    /// Resolves the root on the SDK's blocking worker.
    fn sandbox_root(&self, app_id: &str) -> SdkResult<PathBuf> {
        self.0
            .sandbox_root(app_id.into())
            .map(PathBuf::from)
            .map_err(callback_error)
    }

    /// Resolves a lexically validated virtual path on the SDK's blocking worker.
    fn resolve(&self, app_id: &str, virtual_path: &str) -> SdkResult<PathBuf> {
        self.0
            .resolve(app_id.into(), virtual_path.into())
            .map(PathBuf::from)
            .map_err(callback_error)
    }

    /// Converts a canonical sandbox path on the SDK's blocking worker.
    fn to_virtual(&self, app_id: &str, real_path: &Path) -> SdkResult<String> {
        let path = real_path.to_str().ok_or_else(invalid_encoding)?;
        self.0
            .to_virtual(app_id.into(), path.into())
            .map_err(callback_error)
    }
}

impl MpSdkBuilder {
    /// Installs the trusted native path mapping before the host starts.
    pub fn set_path_resolver(&self, resolver: Arc<dyn VirtualPathResolver>) -> FfiResult<()> {
        let mut foundation = self
            .foundation
            .try_lock()
            .map_err(|_| SdkError::already_exists())?;
        let HostFoundation::Configured { path_resolver, .. } = &mut *foundation else {
            return Err(SdkError::already_exists());
        };
        *path_resolver = Some(Arc::new(NativeVirtualPathResolver(resolver)));
        Ok(())
    }
}

impl AppSession {
    /// Resolves a virtual route for trusted host code and returns the canonical local path.
    pub async fn resolve_virtual_path(&self, path: String) -> FfiResult<String> {
        let resolved = self.core.resolve_virtual_path(path).await?;
        resolved
            .into_os_string()
            .into_string()
            .map_err(|_| invalid_encoding().into())
    }

    /// Returns a Dimina route only when the file still belongs to this bound application.
    pub async fn to_virtual_path(&self, path: String) -> FfiResult<String> {
        Ok(self.core.to_virtual_path(path.into()).await?)
    }
}

/// Preserves the resolver's code without including any local paths from its exception.
fn callback_error(error: SdkError) -> CoreError {
    CoreError::api_failure(
        error.failure().code,
        "native file resolver rejected the path".into(),
    )
}

/// Refuses filenames that cannot be conveyed losslessly to the platform bindings.
fn invalid_encoding() -> CoreError {
    CoreError::api_failure(1103, "path encoding is unsupported".into())
}
