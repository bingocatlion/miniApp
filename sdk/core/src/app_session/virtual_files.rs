//! Checks the native host's Dimina path mapping against the current launch and sandbox.

use std::{
    ffi::OsStr,
    path::{Component, Path, PathBuf},
};

use crate::{
    bridge::virtual_path::VirtualFilePrefix, AppNamespace, MpSdk, SdkError, SdkModule, SdkResult,
};

use super::{AppLifetime, AppSession};

/// Trusted native mapping between Dimina routes and an application's existing files.
pub trait VirtualPathResolver: Send + Sync {
    /// Returns the application's sandbox directory, named with its canonical app ID.
    fn sandbox_root(&self, app_id: &str) -> SdkResult<PathBuf>;

    /// Maps a checked virtual path to an existing file in the application sandbox.
    fn resolve(&self, app_id: &str, virtual_path: &str) -> SdkResult<PathBuf>;

    /// Maps a canonical file path to the corresponding Dimina route.
    fn to_virtual(&self, app_id: &str, real_path: &Path) -> SdkResult<String>;
}

impl AppSession {
    /// Resolves an existing virtual file for a trusted native host.
    pub async fn resolve_virtual_path(&self, path: String) -> SdkResult<PathBuf> {
        self.with_sandbox(move |sandbox| sandbox.resolve(&path))
            .await
    }

    /// Converts an existing local file from this application's sandbox to a Dimina path.
    pub async fn to_virtual_path(&self, path: PathBuf) -> SdkResult<String> {
        self.with_sandbox(move |sandbox| sandbox.to_virtual(&path))
            .await
    }

    /// Checks authorization before scheduling a foreign callback and again before returning its result.
    pub(super) async fn with_sandbox<T: Send + 'static>(
        &self,
        operation: impl FnOnce(Sandbox<'_>) -> SdkResult<T> + Send + 'static,
    ) -> SdkResult<T> {
        let (sdk, _) = self.oauth_context(&[])?;
        self.require_file_access(&sdk)?;
        let lifetime = self.lifetime(&sdk)?;
        let namespace = self.namespace().clone();
        let runtime = sdk.runtime().clone();
        runtime
            .spawn_blocking(move || {
                lifetime.check()?;
                let resolver = sdk.path_resolver.as_deref().ok_or_else(unavailable)?;
                let result = operation(Sandbox {
                    resolver,
                    prefix: &sdk.virtual_file_prefix,
                    namespace: &namespace,
                    lifetime: &lifetime,
                });
                lifetime.check()?;
                result
            })
            .await
            .map_err(|_| unavailable())?
    }

    /// Admits path access for either approved and enabled file or media capability.
    fn require_file_access(&self, sdk: &MpSdk) -> SdkResult<()> {
        sdk.tickets.with_digest(
            &self.ticket,
            self.namespace().app_id(),
            crate::time::utc_now(),
            |policy| {
                let approved =
                    |module: SdkModule| policy.capabilities.iter().any(|cap| cap == module.name());
                let modules = [SdkModule::File, SdkModule::Media];
                if !modules.into_iter().any(approved) {
                    return Err(SdkError::api_failure(
                        3004,
                        "file access not approved".into(),
                    ));
                }
                if !modules
                    .into_iter()
                    .any(|module| approved(module) && sdk.modules().contains(module))
                {
                    return Err(unavailable());
                }
                Ok(())
            },
        )?
    }
}

pub(super) struct Sandbox<'a> {
    resolver: &'a dyn VirtualPathResolver,
    prefix: &'a VirtualFilePrefix,
    namespace: &'a AppNamespace,
    lifetime: &'a AppLifetime,
}

impl Sandbox<'_> {
    /// Checks the virtual route before any host callback and validates the returned file.
    pub(super) fn resolve(&self, virtual_path: &str) -> SdkResult<PathBuf> {
        self.check_virtual(virtual_path)?;
        let root = self.root()?;
        self.lifetime.check()?;
        let path = self
            .resolver
            .resolve(self.namespace.app_id(), virtual_path)?;
        existing_file(&root, &path)
    }

    /// Verifies the reverse mapping points at the same file within the same sandbox.
    pub(super) fn to_virtual(&self, real_path: &Path) -> SdkResult<String> {
        check_local_path(real_path)?;
        let root = self.root()?;
        let file = existing_file(&root, real_path)?;
        self.lifetime.check()?;
        let virtual_path = self.resolver.to_virtual(self.namespace.app_id(), &file)?;
        self.check_virtual(&virtual_path)?;
        self.lifetime.check()?;
        let roundtrip = self
            .resolver
            .resolve(self.namespace.app_id(), &virtual_path)?;
        if existing_file(&root, &roundtrip)? != file {
            return Err(denied());
        }
        Ok(virtual_path)
    }

    /// Opens an image source without following a substituted file symlink or blocking on a pipe.
    #[cfg(feature = "media")]
    pub(super) fn open_source(&self, virtual_path: &str) -> SdkResult<std::fs::File> {
        let path = self.resolve(virtual_path)?;
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let file = options.open(&path).map_err(path_error)?;
        let metadata = file.metadata().map_err(path_error)?;
        if !metadata.is_file() || existing_file(&self.root()?, &path)? != path {
            return Err(denied());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let current = path.symlink_metadata().map_err(path_error)?;
            if (metadata.dev(), metadata.ino()) != (current.dev(), current.ino()) {
                return Err(denied());
            }
        }
        Ok(file)
    }

    /// Creates the app's temporary directory if needed and refuses directory redirection.
    #[cfg(feature = "media")]
    pub(super) fn temporary_directory(&self) -> SdkResult<PathBuf> {
        let temporary = self.root()?.join("tmp");
        match std::fs::create_dir(&temporary) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => {
                return Err(SdkError::file_operation(
                    "cannot create application temporary directory",
                ))
            }
        }
        if temporary.canonicalize().map_err(path_error)? != temporary || !temporary.is_dir() {
            return Err(denied());
        }
        Ok(temporary)
    }

    /// Rejects paths that fail the same lexical rules as a bridge request.
    fn check_virtual(&self, path: &str) -> SdkResult<()> {
        self.prefix
            .contains(path, self.namespace)
            .then_some(())
            .ok_or_else(denied)
    }

    /// Canonicalizes the configured sandbox and rejects a redirected application directory.
    fn root(&self) -> SdkResult<PathBuf> {
        self.lifetime.check()?;
        let app_id = self.namespace.app_id();
        let root = self.resolver.sandbox_root(app_id)?;
        check_local_path(&root)?;
        if root.file_name() != Some(OsStr::new(app_id)) {
            return Err(denied());
        }
        let parent = root
            .parent()
            .ok_or_else(denied)?
            .canonicalize()
            .map_err(path_error)?;
        let root = root.canonicalize().map_err(path_error)?;
        if root != parent.join(app_id) || !root.is_dir() {
            return Err(denied());
        }
        Ok(root)
    }
}

/// Returns the canonical readable path only for a regular file inside the sandbox.
fn existing_file(root: &Path, path: &Path) -> SdkResult<PathBuf> {
    check_local_path(path)?;
    let file = path.canonicalize().map_err(path_error)?;
    if !file.starts_with(root) || !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Err(denied());
    }
    Ok(file)
}

/// Prevents ambiguous relative or upward paths from reaching the filesystem.
fn check_local_path(path: &Path) -> SdkResult<()> {
    (path.is_absolute() && !path.components().any(|part| part == Component::ParentDir))
        .then_some(())
        .ok_or_else(denied)
}

/// Maps lookup errors without sending the user's real path to the caller.
fn path_error(error: std::io::Error) -> SdkError {
    match error.kind() {
        std::io::ErrorKind::NotFound => {
            SdkError::api_failure(1601, "virtual file not found".into())
        }
        _ => denied(),
    }
}

/// Returns the same permission code as the bridge's lexical path check.
fn denied() -> SdkError {
    SdkError::api_failure(1103, "path is outside the application sandbox".into())
}

/// Reports an instance without an available path-resolution port.
fn unavailable() -> SdkError {
    SdkError::api_failure(9012, "virtual file resolver unavailable".into())
}
