//! Capability module selection for a platform SDK foundation.

use crate::{SdkError, SdkResult};

/// A capability module that a trusted SDK host can enable independently.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum SdkModule {
    /// File transfers.
    File,
    /// Media operations.
    Media,
    /// Application key-value storage.
    Store,
    /// Requests to destinations approved for the application.
    Request,
    /// The mini-program update and telemetry bridge.
    Updates,
    /// Wire2 instant messaging.
    Im,
    /// Native peer-to-peer transport over the IM control plane.
    P2p,
}

impl SdkModule {
    const ALL: [Self; 7] = [
        Self::File,
        Self::Media,
        Self::Store,
        Self::Request,
        Self::Updates,
        Self::Im,
        Self::P2p,
    ];

    /// Reports whether this target contains the requested capability module.
    pub(crate) const fn is_compiled(self) -> bool {
        match self {
            Self::File => cfg!(feature = "file"),
            Self::Media => cfg!(feature = "media"),
            Self::Store => cfg!(feature = "store"),
            Self::Request => cfg!(feature = "request"),
            Self::Updates => cfg!(feature = "updates"),
            Self::Im => cfg!(feature = "im"),
            Self::P2p => cfg!(all(feature = "p2p", not(target_arch = "wasm32"))),
        }
    }

    /// Maps the module to its stable capability and Cargo feature name.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Media => "media",
            Self::Store => "store",
            Self::Request => "request",
            Self::Updates => "updates",
            Self::Im => "im",
            Self::P2p => "p2p",
        }
    }

    /// Resolves a generated bridge feature to its configurable host module.
    #[cfg(feature = "updates")]
    pub(crate) fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|module| module.name() == name)
    }
}

/// Immutable selection of configured SDK capability modules.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModuleSet(u8);

impl ModuleSet {
    /// Starts with no enabled modules.
    pub const fn empty() -> Self {
        Self(0)
    }

    /// Selects all modules available in the current artifact.
    pub fn compiled() -> Self {
        SdkModule::ALL
            .into_iter()
            .filter(|module| module.is_compiled())
            .fold(Self::empty(), Self::with)
    }

    /// Adds a module to the selection.
    pub const fn with(self, module: SdkModule) -> Self {
        Self(self.0 | (1 << module as u8))
    }

    /// Reports whether the module is enabled by the host.
    pub const fn contains(self, module: SdkModule) -> bool {
        self.0 & (1 << module as u8) != 0
    }

    /// Prevents a launch from invoking a module disabled by its host.
    #[cfg(all(
        feature = "updates",
        any(
            feature = "file",
            feature = "store",
            feature = "im",
            feature = "request"
        )
    ))]
    pub(crate) fn require(self, module: SdkModule) -> SdkResult<()> {
        self.contains(module).then_some(()).ok_or_else(|| {
            SdkError::api_failure(
                9012,
                format!("{} module is disabled by the SDK host", module.name()),
            )
        })
    }

    /// Rejects unavailable module configuration before taking ownership of storage or a runtime.
    pub(crate) fn validate(self) -> SdkResult<()> {
        if let Some(module) = SdkModule::ALL
            .into_iter()
            .find(|module| self.contains(*module) && !module.is_compiled())
        {
            return Err(SdkError::api_failure(
                9012,
                format!("{} module is not compiled for this target", module.name()),
            ));
        }
        if self.contains(SdkModule::P2p) && !self.contains(SdkModule::Im) {
            return Err(SdkError::api_failure(9012, "p2p module requires im".into()));
        }
        Ok(())
    }
}
