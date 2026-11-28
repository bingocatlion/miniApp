//! IM client runtime (feature `im`).
//!
//! f6 design D8 target layout: `im/{client, sync/, adapter, transport/, dialog, session, outbox,
//! credentials}`. f6 task 2.4 starts it with [`sync`]; the remaining upstream IM modules
//! (`messaging_client`, `im_protocol_adapter`, `transport/`, ...) are still at the crate root
//! behind `im` and move here with f6 group 9.

#[cfg(feature = "updates")]
pub mod app_runtime;
pub mod credentials;
pub mod outbox;
pub mod sync;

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
