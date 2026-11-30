//! Canonical, tenant-scoped channel delivery topic helpers.

/// A validated channel delivery topic scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelTopic {
    pub app_id: i64,
    pub channel_id: i64,
}

impl ChannelTopic {
    /// Creates a canonical topic scope when both identifiers are positive.
    pub fn new(app_id: i64, channel_id: i64) -> Option<Self> {
        (app_id > 0 && channel_id > 0).then_some(Self { app_id, channel_id })
    }

    /// Returns the only accepted channel delivery topic representation.
    pub fn as_topic(self) -> String {
        format!("channel:{}:{}", self.app_id, self.channel_id)
    }

    /// Parses only `channel:{app_id}:{channel_id}` with positive identifiers.
    /// Legacy unscoped forms are intentionally rejected.
    pub fn parse(topic: &str) -> Option<Self> {
        let mut parts = topic.trim().split(':');
        if parts.next()? != "channel" {
            return None;
        }
        let app_id = parts.next()?.parse().ok()?;
        let channel_id = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Self::new(app_id, channel_id)
    }
}

#[cfg(test)]
mod tests {
    use super::ChannelTopic;

    #[test]
    fn parses_only_canonical_positive_channel_topics() {
        let topic = ChannelTopic::new(7, 42).expect("positive IDs are valid");
        assert_eq!(topic.as_topic(), "channel:7:42");
        assert_eq!(ChannelTopic::parse("channel:7:42"), Some(topic));
        assert_eq!(ChannelTopic::parse("channel:42"), None);
        assert_eq!(ChannelTopic::parse("channel/7/42"), None);
        assert_eq!(ChannelTopic::parse("channel:0:42"), None);
        assert_eq!(ChannelTopic::parse("channel:7:0"), None);
        assert_eq!(ChannelTopic::parse("channel:7:42:extra"), None);
    }
}
