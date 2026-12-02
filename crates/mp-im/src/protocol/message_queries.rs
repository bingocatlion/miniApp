//! Compatibility catalog for message queries with repository-backed host handlers.

use im_protocol::{protocol::ApiMethodId, server::rpc::RpcHandler};

use crate::routing::MethodMeta;

/// Native query handlers supplied by the host.
pub struct MessageQueryHandlers {
    pub messages: Box<dyn RpcHandler>,
    pub message_views: Box<dyn RpcHandler>,
    pub chats: Box<dyn RpcHandler>,
    pub dialogs: Box<dyn RpcHandler>,
    pub history: Box<dyn RpcHandler>,
    pub replies: Box<dyn RpcHandler>,
    pub unread_mentions: Box<dyn RpcHandler>,
    pub recent_locations: Box<dyn RpcHandler>,
}

impl MessageQueryHandlers {
    /// Associates host callbacks with the fixed query metadata in compatibility order.
    pub fn entries(self) -> [(MethodMeta, Box<dyn RpcHandler>); 8] {
        use ApiMethodId::*;
        [
            (
                ApiMessagesGetmessages,
                "messages.getMessages",
                self.messages,
            ),
            (
                ApiMessagesGetmessagesviews,
                "messages.getMessagesViews",
                self.message_views,
            ),
            (ApiMessagesGetchats, "messages.getChats", self.chats),
            (ApiMessagesGetdialogs, "messages.getDialogs", self.dialogs),
            (ApiMessagesGethistory, "messages.getHistory", self.history),
            (ApiMessagesGetreplies, "messages.getReplies", self.replies),
            (
                ApiMessagesGetunreadmentions,
                "messages.getUnreadMentions",
                self.unread_mentions,
            ),
            (
                ApiMessagesGetrecentlocations,
                "messages.getRecentLocations",
                self.recent_locations,
            ),
        ]
        .map(|(id, name, handler)| {
            (
                MethodMeta {
                    method_id: id as i32,
                    name: name.into(),
                    mutating: false,
                    requires_auth: true,
                    revoke_time_limit: None,
                },
                handler,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::{ProtocolResult, RpcContext};

    struct Fixture(ApiMethodId);

    impl RpcHandler for Fixture {
        /// Reports the bound handler's ID through the stub payload.
        fn handle(&self, _: &RpcContext, _: &[u8]) -> ProtocolResult<Vec<u8>> {
            Ok(self.method_id().to_le_bytes().to_vec())
        }

        /// Keeps each bound handler distinct.
        fn method_id(&self) -> i32 {
            self.0 as i32
        }

        /// Uses the standard timeout of the query fixtures.
        fn timeout(&self) -> std::time::Duration {
            std::time::Duration::from_secs(5)
        }
    }

    /// The shared assignments retain compatibility order, auth policy, and handler identity.
    #[test]
    fn should_bind_message_query_handlers_in_catalog_order() {
        use ApiMethodId::*;
        let entries = MessageQueryHandlers {
            messages: Box::new(Fixture(ApiMessagesGetmessages)),
            message_views: Box::new(Fixture(ApiMessagesGetmessagesviews)),
            chats: Box::new(Fixture(ApiMessagesGetchats)),
            dialogs: Box::new(Fixture(ApiMessagesGetdialogs)),
            history: Box::new(Fixture(ApiMessagesGethistory)),
            replies: Box::new(Fixture(ApiMessagesGetreplies)),
            unread_mentions: Box::new(Fixture(ApiMessagesGetunreadmentions)),
            recent_locations: Box::new(Fixture(ApiMessagesGetrecentlocations)),
        }
        .entries();
        let expected = [
            (ApiMessagesGetmessages, "messages.getMessages"),
            (ApiMessagesGetmessagesviews, "messages.getMessagesViews"),
            (ApiMessagesGetchats, "messages.getChats"),
            (ApiMessagesGetdialogs, "messages.getDialogs"),
            (ApiMessagesGethistory, "messages.getHistory"),
            (ApiMessagesGetreplies, "messages.getReplies"),
            (ApiMessagesGetunreadmentions, "messages.getUnreadMentions"),
            (ApiMessagesGetrecentlocations, "messages.getRecentLocations"),
        ];
        for ((metadata, handler), (id, name)) in entries.into_iter().zip(expected) {
            assert_eq!(metadata.method_id, id as i32);
            assert_eq!(handler.method_id(), id as i32);
            assert_eq!(metadata.name, name);
            assert!(metadata.requires_auth);
            assert!(!metadata.mutating);
            assert_eq!(metadata.revoke_time_limit, None);
        }
    }
}
