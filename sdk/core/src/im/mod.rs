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

/// Parses a canonical DM reference and requires the authenticated account to be a member.
#[cfg(any(feature = "updates", not(target_arch = "wasm32")))]
fn private_conversation(
    conversation: &str,
    user_id: i64,
) -> crate::SdkResult<im_protocol::protocol::ConversationRef> {
    use im_protocol::protocol::{ConversationKind, ConversationRef};

    let invalid = || {
        crate::SdkError::InvalidInput(
            "conversation must use dm:<low>:<high> and include this account".into(),
        )
    };
    let mut parts = conversation.split(':');
    let (Some("dm"), Some(low), Some(high), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(invalid());
    };
    let user_lo: i64 = low.parse().map_err(|_| invalid())?;
    let user_hi: i64 = high.parse().map_err(|_| invalid())?;
    if user_lo <= 0
        || user_lo > user_hi
        || ![user_lo, user_hi].contains(&user_id)
        || user_lo.to_string() != low
        || user_hi.to_string() != high
    {
        return Err(invalid());
    }
    Ok(ConversationRef {
        kind: ConversationKind::Dm as i32,
        user_lo,
        user_hi,
        id: 0,
    })
}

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
