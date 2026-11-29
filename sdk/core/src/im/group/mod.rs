//! Split group/channel session SDK implementation assembled from domain files.

pub use super::session_rpc::{ProtocolClientRpcTransport, SessionRpcTransport};

include!("common.rs");
include!("account_session.rs");
#[cfg(feature = "im-group")]
include!("group_rpc.rs");
include!("group_ops.rs");
#[cfg(feature = "im-group")]
include!("channel_ops.rs");
#[cfg(feature = "im-group")]
include!("peer_ops.rs");
