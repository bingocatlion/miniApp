//! Dialog identities and, for P2P builds, unified conversation listing.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[cfg(feature = "p2p")]
pub mod conversations;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerType {
    User,
    Chat,
    Channel,
    SecretChat,
}

impl PeerType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Chat => "chat",
            Self::Channel => "channel",
            Self::SecretChat => "secret_chat",
        }
    }
}

impl fmt::Display for PeerType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str((*self).as_str())
    }
}

impl FromStr for PeerType {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "user" => Ok(Self::User),
            "chat" => Ok(Self::Chat),
            "channel" => Ok(Self::Channel),
            "secret_chat" => Ok(Self::SecretChat),
            _ => Err(format!("unsupported peer_type: {s}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DialogId {
    pub app_id: i64,
    pub peer_type: PeerType,
    pub peer_id: i64,
}

impl DialogId {
    pub fn new(app_id: i64, peer_type: PeerType, peer_id: i64) -> Self {
        Self {
            app_id,
            peer_type,
            peer_id,
        }
    }

    pub fn to_key(self) -> String {
        format!(
            "{}:{}:{}",
            self.app_id,
            self.peer_type.as_str(),
            self.peer_id
        )
    }
}

impl fmt::Display for DialogId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_key())
    }
}

impl FromStr for DialogId {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut parts = s.split(':');

        let app_id = parts
            .next()
            .ok_or_else(|| "missing app_id".to_string())?
            .parse::<i64>()
            .map_err(|_| format!("invalid app_id: {s}"))?;

        let peer_type = parts
            .next()
            .ok_or_else(|| "missing peer_type".to_string())?
            .parse::<PeerType>()?;

        let peer_id = parts
            .next()
            .ok_or_else(|| "missing peer_id".to_string())?
            .parse::<i64>()
            .map_err(|_| format!("invalid peer_id: {s}"))?;

        if parts.next().is_some() {
            return Err(format!("invalid dialog key format: {s}"));
        }

        Ok(Self::new(app_id, peer_type, peer_id))
    }
}

#[cfg(test)]
mod tests {
    use super::{DialogId, PeerType};

    #[test]
    fn dialog_id_to_key_roundtrip() {
        let dialog = DialogId::new(1001, PeerType::Channel, 7788);
        let key = dialog.to_key();
        assert_eq!(key, "1001:channel:7788");

        let parsed: DialogId = key.parse().expect("dialog key should parse");
        assert_eq!(parsed, dialog);
    }

    #[test]
    fn serde_roundtrip() {
        let dialog = DialogId::new(42, PeerType::SecretChat, 7);
        let json = serde_json::to_string(&dialog).expect("serialize dialog id");
        let decoded: DialogId = serde_json::from_str(&json).expect("deserialize dialog id");
        assert_eq!(decoded, dialog);
    }

    #[test]
    fn invalid_format_rejected() {
        assert!("1001:user".parse::<DialogId>().is_err());
        assert!("1001:unknown:1".parse::<DialogId>().is_err());
        assert!("x:user:1".parse::<DialogId>().is_err());
    }
}
