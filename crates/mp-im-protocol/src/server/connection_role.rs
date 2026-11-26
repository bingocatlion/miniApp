//! Connection-level role classification for RPC isolation and push filtering.

use crate::wire2::resume::ResumeGate;

/// Role assigned to one transport connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ConnectionRole {
    /// Connection is authenticated but no business RPC has classified it yet.
    #[default]
    Pending,
    /// Normal messaging connection. It can receive updates and non-file RPCs.
    Normal,
    /// Dedicated file-transfer connection. It must not receive updates.
    FileTransferOnly,
}

impl ConnectionRole {
    /// Returns true when server-initiated updates may be pushed to this role.
    pub fn accepts_updates(self) -> bool {
        matches!(self, Self::Normal)
    }

    /// Returns true when this role may execute non-file RPC methods.
    pub fn accepts_non_file_rpc(self) -> bool {
        matches!(self, Self::Pending | Self::Normal)
    }

    /// Returns true when this role is dedicated to file transfer.
    pub fn is_file_transfer_only(self) -> bool {
        matches!(self, Self::FileTransferOnly)
    }
}

impl From<ResumeGate> for ConnectionRole {
    /// Maps the detached gate to the role installed on the resumed link.
    fn from(gate: ResumeGate) -> Self {
        match gate {
            ResumeGate::Pending => Self::Pending,
            ResumeGate::FileTransferOnly => Self::FileTransferOnly,
            ResumeGate::Synchronized => Self::Normal,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_role_accepts_updates_only_for_normal() {
        assert!(!ConnectionRole::Pending.accepts_updates());
        assert!(ConnectionRole::Normal.accepts_updates());
        assert!(!ConnectionRole::FileTransferOnly.accepts_updates());
    }

    #[test]
    fn connection_role_non_file_rpc_is_rejected_for_file_transfer_only() {
        assert!(ConnectionRole::Pending.accepts_non_file_rpc());
        assert!(ConnectionRole::Normal.accepts_non_file_rpc());
        assert!(!ConnectionRole::FileTransferOnly.accepts_non_file_rpc());
        assert!(ConnectionRole::FileTransferOnly.is_file_transfer_only());
    }
}
