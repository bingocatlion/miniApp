//! IM client runtime (feature `im`).
//!
//! Application sessions use the credential provider and Wire2 adapter to establish a
//! transport, then attach the account session, outbox and incremental synchronization.

pub mod adapter;
pub mod client;
pub mod credentials;
pub mod dialog;
pub mod group;
pub mod group_operations;
pub mod group_view;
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

/// Parses a canonical PLAIN conversation. Basic-group access is checked by the gateway.
fn plain_conversation(
    conversation: &str,
    user_id: i64,
) -> crate::SdkResult<im_protocol::protocol::ConversationRef> {
    use im_protocol::protocol::{ConversationKind, ConversationRef};

    let Some(raw_id) = conversation.strip_prefix("chat:") else {
        return private_conversation(conversation, user_id);
    };
    let id = raw_id
        .parse::<i64>()
        .ok()
        .filter(|id| user_id > 0 && *id > 0 && id.to_string() == raw_id)
        .ok_or_else(|| crate::SdkError::InvalidInput("invalid basic group reference".into()))?;
    Ok(ConversationRef {
        kind: ConversationKind::Chat as i32,
        id,
        ..Default::default()
    })
}

#[cfg(all(test, feature = "updates"))]
mod history_conversation_tests {
    use super::plain_conversation;
    use im_protocol::protocol::{ConversationKind, ConversationRef};

    /// Keeps decimal group coordinates exact while preserving the private owner check.
    #[test]
    fn should_resolve_application_history_references_without_narrowing_group_ids() {
        for (reference, expected) in [
            (
                "chat:9223372036854775807",
                ConversationRef {
                    kind: ConversationKind::Chat as i32,
                    id: i64::MAX,
                    ..Default::default()
                },
            ),
            (
                "dm:3:8",
                ConversationRef {
                    kind: ConversationKind::Dm as i32,
                    user_lo: 3,
                    user_hi: 8,
                    ..Default::default()
                },
            ),
        ] {
            assert_eq!(plain_conversation(reference, 8).unwrap(), expected);
        }
        for invalid in [
            "chat:0",
            "chat:01",
            "chat:+1",
            "chat:-1",
            "chat:9223372036854775808",
            "chat:2:3",
            "channel:5",
            "dm:2:3",
        ] {
            assert!(plain_conversation(invalid, 8).is_err(), "{invalid}");
        }
        assert!(plain_conversation("chat:1", 0).is_err());
    }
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
