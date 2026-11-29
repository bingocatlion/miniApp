//! IM client runtime (feature `im`).
//!
//! Application sessions use the credential provider and Wire2 adapter to establish a
//! transport, then attach the account session, outbox and incremental synchronization.

pub mod adapter;
pub mod client;
pub mod credentials;
pub mod dialog;
pub mod group;
pub mod outbox;
#[cfg(feature = "updates")]
pub mod session;
pub(crate) mod session_rpc;
pub mod sync;
pub mod transport;

/// Application session under its original module path.
#[cfg(feature = "updates")]
pub use session as app_runtime;

/// Requested encryption mode for an application IM channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImEncryption {
    /// The supported PLAIN message envelope.
    Plain,
    /// End-to-end encryption reserved for a future release.
    E2ee,
}

impl ImEncryption {
    /// Rejects an unavailable mode before any channel work begins.
    pub fn check_supported(self) -> Result<(), crate::errors::SdkError> {
        match self {
            Self::Plain => Ok(()),
            Self::E2ee => {
                tracing::debug!(?self, "application IM channel encryption unavailable");
                Err(encryption_disabled())
            }
        }
    }
}

/// Reports reserved encryption consistently for session opening and message submission.
fn encryption_disabled() -> crate::errors::SdkError {
    crate::errors::SdkError::Api {
        code: 9012,
        message: "application IM encryption mode is unavailable".into(),
    }
}
