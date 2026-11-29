use std::time::Duration;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::ApiMethodId;
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;

use super::gateway::method_descriptor::find_method_descriptor;
use super::gateway::method_registry::{MethodMeta, MethodRegistry};

struct MessagesNotImplementedHandler {
    method_id: i32,
    method_name: &'static str,
}

impl MessagesNotImplementedHandler {
    fn new(method_id: i32, method_name: &'static str) -> Self {
        Self {
            method_id,
            method_name,
        }
    }
}

impl RpcHandler for MessagesNotImplementedHandler {
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::RpcError {
            code: 501,
            message: format!("{} not implemented", self.method_name),
        })
    }

    fn method_id(&self) -> i32 {
        self.method_id
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(5)
    }
}

/// Registers the messages family with the PostgreSQL envelope inbox runtime.
#[cfg(feature = "diesel-backend")]
pub fn register_messages_with_envelope_inbox(
    registry: &mut MethodRegistry,
    pool: crate::db::DbPool,
) {
    let [get_inbox, ack_inbox] = mp_im::envelope::rpc::inbox_handlers(pool);
    register_messages_handlers(registry, None, Some(get_inbox), Some(ack_inbox));
}

/// Registers the complete negotiated message runtime over the production IM pool.
#[cfg(feature = "diesel-backend")]
pub fn register_messages_with_envelope_runtime(
    registry: &mut MethodRegistry,
    pool: crate::db::DbPool,
    updates: std::sync::Arc<crate::updates::manager::UpdatesManager>,
    billing: std::sync::Arc<dyn crate::services::billing_checker::BillingChecker>,
) {
    use super::message_ops_handlers::block_on_billing;
    use crate::services::billing_checker::quota_error_to_protocol_error;

    let [send, get_inbox, ack_inbox] = mp_im::envelope::rpc::message_handlers(
        pool,
        move |app_id| {
            block_on_billing(billing.check_message_quota(app_id)).map_err(|error| {
                quota_error_to_protocol_error(
                    error
                        .with_scope(app_id.to_string())
                        .with_resource("message_send"),
                )
            })
        },
        move |update| updates.publish_pts_push(update),
    );
    register_messages_handlers(registry, Some(send), Some(get_inbox), Some(ack_inbox));
}

/// Registers explicit unavailable responses for message methods that lack business handlers.
pub fn register_messages_unsupported_handlers(registry: &mut MethodRegistry) {
    register_messages_handlers(registry, None, None, None);
}

/// Registers each catalog method once, using the inbox implementation when supplied.
fn register_messages_handlers(
    registry: &mut MethodRegistry,
    mut send: Option<Box<dyn RpcHandler>>,
    mut get_inbox: Option<Box<dyn RpcHandler>>,
    mut ack_inbox: Option<Box<dyn RpcHandler>>,
) {
    let methods: Vec<(i32, &'static str)> = vec![
        (
            ApiMethodId::ApiMessagesAccepturlauth as i32,
            "ApiMessagesAccepturlauth",
        ),
        (
            ApiMethodId::ApiMessagesAppendtodolist as i32,
            "ApiMessagesAppendtodolist",
        ),
        (
            ApiMethodId::ApiMessagesCheckchatinvite as i32,
            "ApiMessagesCheckchatinvite",
        ),
        (
            ApiMethodId::ApiMessagesCheckhistoryimport as i32,
            "ApiMessagesCheckhistoryimport",
        ),
        (
            ApiMethodId::ApiMessagesCheckhistoryimportpeer as i32,
            "ApiMessagesCheckhistoryimportpeer",
        ),
        (
            ApiMethodId::ApiMessagesCheckquickreplyshortcut as i32,
            "ApiMessagesCheckquickreplyshortcut",
        ),
        (
            ApiMethodId::ApiMessagesClicksponsoredmessage as i32,
            "ApiMessagesClicksponsoredmessage",
        ),
        (
            ApiMethodId::ApiMessagesDeleteexportedchatinvite as i32,
            "ApiMessagesDeleteexportedchatinvite",
        ),
        (
            ApiMethodId::ApiMessagesDeletehistory as i32,
            "ApiMessagesDeletehistory",
        ),
        (
            ApiMethodId::ApiMessagesDeletefactcheck as i32,
            "ApiMessagesDeletefactcheck",
        ),
        (
            ApiMethodId::ApiMessagesDeletephonecallhistory as i32,
            "ApiMessagesDeletephonecallhistory",
        ),
        (
            ApiMethodId::ApiMessagesDeletequickreplymessages as i32,
            "ApiMessagesDeletequickreplymessages",
        ),
        (
            ApiMethodId::ApiMessagesDeletequickreplyshortcut as i32,
            "ApiMessagesDeletequickreplyshortcut",
        ),
        (
            ApiMethodId::ApiMessagesDeleterevokedexportedchatinvites as i32,
            "ApiMessagesDeleterevokedexportedchatinvites",
        ),
        (
            ApiMethodId::ApiMessagesDeletesavedhistory as i32,
            "ApiMessagesDeletesavedhistory",
        ),
        (
            ApiMethodId::ApiMessagesDeletescheduledmessages as i32,
            "ApiMessagesDeletescheduledmessages",
        ),
        (
            ApiMethodId::ApiMessagesEditchatdefaultbannedrights as i32,
            "ApiMessagesEditchatdefaultbannedrights",
        ),
        (
            ApiMethodId::ApiMessagesEditchatphoto as i32,
            "ApiMessagesEditchatphoto",
        ),
        (
            ApiMethodId::ApiMessagesEditexportedchatinvite as i32,
            "ApiMessagesEditexportedchatinvite",
        ),
        (
            ApiMethodId::ApiMessagesEditfactcheck as i32,
            "ApiMessagesEditfactcheck",
        ),
        (
            ApiMethodId::ApiMessagesEditinlinebotmessage as i32,
            "ApiMessagesEditinlinebotmessage",
        ),
        (
            ApiMethodId::ApiMessagesEditquickreplyshortcut as i32,
            "ApiMessagesEditquickreplyshortcut",
        ),
        (
            ApiMethodId::ApiMessagesExportchatinvite as i32,
            "ApiMessagesExportchatinvite",
        ),
        (
            ApiMethodId::ApiMessagesFavesticker as i32,
            "ApiMessagesFavesticker",
        ),
        (
            ApiMethodId::ApiMessagesGetadminswithinvites as i32,
            "ApiMessagesGetadminswithinvites",
        ),
        (
            ApiMethodId::ApiMessagesGetalldrafts as i32,
            "ApiMessagesGetalldrafts",
        ),
        (
            ApiMethodId::ApiMessagesGetattachmenubot as i32,
            "ApiMessagesGetattachmenubot",
        ),
        (
            ApiMethodId::ApiMessagesGetbotapp as i32,
            "ApiMessagesGetbotapp",
        ),
        (
            ApiMethodId::ApiMessagesGetbotcallbackanswer as i32,
            "ApiMessagesGetbotcallbackanswer",
        ),
        (
            ApiMethodId::ApiMessagesGetchatinviteimporters as i32,
            "ApiMessagesGetchatinviteimporters",
        ),
        (
            ApiMethodId::ApiMessagesGetdocumentbyhash as i32,
            "ApiMessagesGetdocumentbyhash",
        ),
        (
            ApiMethodId::ApiMessagesGetexportedchatinvite as i32,
            "ApiMessagesGetexportedchatinvite",
        ),
        (
            ApiMethodId::ApiMessagesGetexportedchatinvites as i32,
            "ApiMessagesGetexportedchatinvites",
        ),
        (
            ApiMethodId::ApiMessagesGetextendedmedia as i32,
            "ApiMessagesGetextendedmedia",
        ),
        (
            ApiMethodId::ApiMessagesGetfactcheck as i32,
            "ApiMessagesGetfactcheck",
        ),
        (
            ApiMethodId::ApiMessagesGetgamehighscores as i32,
            "ApiMessagesGetgamehighscores",
        ),
        (
            ApiMethodId::ApiMessagesGetinlinebotresults as i32,
            "ApiMessagesGetinlinebotresults",
        ),
        (
            ApiMethodId::ApiMessagesGetinlinegamehighscores as i32,
            "ApiMessagesGetinlinegamehighscores",
        ),
        (
            ApiMethodId::ApiMessagesGetmessagereactionslist as i32,
            "ApiMessagesGetmessagereactionslist",
        ),
        (
            ApiMethodId::ApiMessagesGetmessagereadparticipants as i32,
            "ApiMessagesGetmessagereadparticipants",
        ),
        (
            ApiMethodId::ApiMessagesGetoutboxreaddate as i32,
            "ApiMessagesGetoutboxreaddate",
        ),
        (
            ApiMethodId::ApiMessagesGetpaidreactionprivacy as i32,
            "ApiMessagesGetpaidreactionprivacy",
        ),
        (
            ApiMethodId::ApiMessagesGetpollresults as i32,
            "ApiMessagesGetpollresults",
        ),
        (
            ApiMethodId::ApiMessagesGetpollvotes as i32,
            "ApiMessagesGetpollvotes",
        ),
        (
            ApiMethodId::ApiMessagesGetpreparedinlinemessage as i32,
            "ApiMessagesGetpreparedinlinemessage",
        ),
        (
            ApiMethodId::ApiMessagesGetquickreplies as i32,
            "ApiMessagesGetquickreplies",
        ),
        (
            ApiMethodId::ApiMessagesGetquickreplymessages as i32,
            "ApiMessagesGetquickreplymessages",
        ),
        (
            ApiMethodId::ApiMessagesGetsavedhistory as i32,
            "ApiMessagesGetsavedhistory",
        ),
        (
            ApiMethodId::ApiMessagesGetscheduledhistory as i32,
            "ApiMessagesGetscheduledhistory",
        ),
        (
            ApiMethodId::ApiMessagesGetscheduledmessages as i32,
            "ApiMessagesGetscheduledmessages",
        ),
        (
            ApiMethodId::ApiMessagesGetsearchcounters as i32,
            "ApiMessagesGetsearchcounters",
        ),
        (
            ApiMethodId::ApiMessagesGetsearchresultscalendar as i32,
            "ApiMessagesGetsearchresultscalendar",
        ),
        (
            ApiMethodId::ApiMessagesGetsearchresultspositions as i32,
            "ApiMessagesGetsearchresultspositions",
        ),
        (
            ApiMethodId::ApiMessagesGetsplitranges as i32,
            "ApiMessagesGetsplitranges",
        ),
        (
            ApiMethodId::ApiMessagesGetsponsoredmessages as i32,
            "ApiMessagesGetsponsoredmessages",
        ),
        (
            ApiMethodId::ApiMessagesGetunreadreactions as i32,
            "ApiMessagesGetunreadreactions",
        ),
        (
            ApiMethodId::ApiMessagesGetwebpage as i32,
            "ApiMessagesGetwebpage",
        ),
        (
            ApiMethodId::ApiMessagesGetwebpagepreview as i32,
            "ApiMessagesGetwebpagepreview",
        ),
        (
            ApiMethodId::ApiMessagesHidepeersettingsbar as i32,
            "ApiMessagesHidepeersettingsbar",
        ),
        (
            ApiMethodId::ApiMessagesImportchatinvite as i32,
            "ApiMessagesImportchatinvite",
        ),
        (
            ApiMethodId::ApiMessagesInithistoryimport as i32,
            "ApiMessagesInithistoryimport",
        ),
        (
            ApiMethodId::ApiMessagesInstallstickerset as i32,
            "ApiMessagesInstallstickerset",
        ),
        (
            ApiMethodId::ApiMessagesMigratechat as i32,
            "ApiMessagesMigratechat",
        ),
        (
            ApiMethodId::ApiMessagesProlongwebview as i32,
            "ApiMessagesProlongwebview",
        ),
        (
            ApiMethodId::ApiMessagesRatetranscribedaudio as i32,
            "ApiMessagesRatetranscribedaudio",
        ),
        (
            ApiMethodId::ApiMessagesReadreactions as i32,
            "ApiMessagesReadreactions",
        ),
        (
            ApiMethodId::ApiMessagesReadsavedhistory as i32,
            "ApiMessagesReadsavedhistory",
        ),
        (
            ApiMethodId::ApiMessagesReorderpinnedforumtopics as i32,
            "ApiMessagesReorderpinnedforumtopics",
        ),
        (
            ApiMethodId::ApiMessagesReorderquickreplies as i32,
            "ApiMessagesReorderquickreplies",
        ),
        (
            ApiMethodId::ApiMessagesReorderstickersets as i32,
            "ApiMessagesReorderstickersets",
        ),
        (
            ApiMethodId::ApiMessagesReportmessagesdelivery as i32,
            "ApiMessagesReportmessagesdelivery",
        ),
        (ApiMethodId::ApiMessagesReport as i32, "ApiMessagesReport"),
        (
            ApiMethodId::ApiMessagesReportreaction as i32,
            "ApiMessagesReportreaction",
        ),
        (
            ApiMethodId::ApiMessagesReportsponsoredmessage as i32,
            "ApiMessagesReportsponsoredmessage",
        ),
        (
            ApiMethodId::ApiMessagesRequestappwebview as i32,
            "ApiMessagesRequestappwebview",
        ),
        (
            ApiMethodId::ApiMessagesRequestmainwebview as i32,
            "ApiMessagesRequestmainwebview",
        ),
        (
            ApiMethodId::ApiMessagesRequestsimplewebview as i32,
            "ApiMessagesRequestsimplewebview",
        ),
        (
            ApiMethodId::ApiMessagesRequesturlauth as i32,
            "ApiMessagesRequesturlauth",
        ),
        (
            ApiMethodId::ApiMessagesRequestwebview as i32,
            "ApiMessagesRequestwebview",
        ),
        (
            ApiMethodId::ApiMessagesSavedefaultsendas as i32,
            "ApiMessagesSavedefaultsendas",
        ),
        (
            ApiMethodId::ApiMessagesSavedraft as i32,
            "ApiMessagesSavedraft",
        ),
        (ApiMethodId::ApiMessagesSavegif as i32, "ApiMessagesSavegif"),
        (
            ApiMethodId::ApiMessagesSavepreparedinlinemessage as i32,
            "ApiMessagesSavepreparedinlinemessage",
        ),
        (
            ApiMethodId::ApiMessagesSearchemojistickersets as i32,
            "ApiMessagesSearchemojistickersets",
        ),
        (
            ApiMethodId::ApiMessagesSearchglobal as i32,
            "ApiMessagesSearchglobal",
        ),
        (
            ApiMethodId::ApiMessagesSearchsentmedia as i32,
            "ApiMessagesSearchsentmedia",
        ),
        (
            ApiMethodId::ApiMessagesSearchstickers as i32,
            "ApiMessagesSearchstickers",
        ),
        (
            ApiMethodId::ApiMessagesSendbotrequestedpeer as i32,
            "ApiMessagesSendbotrequestedpeer",
        ),
        (
            ApiMethodId::ApiMessagesSendinlinebotresult as i32,
            "ApiMessagesSendinlinebotresult",
        ),
        (
            ApiMethodId::ApiMessagesSendpaidreaction as i32,
            "ApiMessagesSendpaidreaction",
        ),
        (
            ApiMethodId::ApiMessagesSendquickreplymessages as i32,
            "ApiMessagesSendquickreplymessages",
        ),
        (
            ApiMethodId::ApiMessagesSendscheduledmessages as i32,
            "ApiMessagesSendscheduledmessages",
        ),
        (
            ApiMethodId::ApiMessagesSendvote as i32,
            "ApiMessagesSendvote",
        ),
        (
            ApiMethodId::ApiMessagesSendwebviewdata as i32,
            "ApiMessagesSendwebviewdata",
        ),
        (
            ApiMethodId::ApiMessagesSendwebviewresultmessage as i32,
            "ApiMessagesSendwebviewresultmessage",
        ),
        (
            ApiMethodId::ApiMessagesSetbotcallbackanswer as i32,
            "ApiMessagesSetbotcallbackanswer",
        ),
        (
            ApiMethodId::ApiMessagesSetbotprecheckoutresults as i32,
            "ApiMessagesSetbotprecheckoutresults",
        ),
        (
            ApiMethodId::ApiMessagesSetbotshippingresults as i32,
            "ApiMessagesSetbotshippingresults",
        ),
        (
            ApiMethodId::ApiMessagesSetchatavailablereactions as i32,
            "ApiMessagesSetchatavailablereactions",
        ),
        (
            ApiMethodId::ApiMessagesSetchattheme as i32,
            "ApiMessagesSetchattheme",
        ),
        (
            ApiMethodId::ApiMessagesSetchatwallpaper as i32,
            "ApiMessagesSetchatwallpaper",
        ),
        (
            ApiMethodId::ApiMessagesSetdefaulthistoryttl as i32,
            "ApiMessagesSetdefaulthistoryttl",
        ),
        (
            ApiMethodId::ApiMessagesSetdefaultreaction as i32,
            "ApiMessagesSetdefaultreaction",
        ),
        (
            ApiMethodId::ApiMessagesSetgamescore as i32,
            "ApiMessagesSetgamescore",
        ),
        (
            ApiMethodId::ApiMessagesSethistoryttl as i32,
            "ApiMessagesSethistoryttl",
        ),
        (
            ApiMethodId::ApiMessagesSetinlinebotresults as i32,
            "ApiMessagesSetinlinebotresults",
        ),
        (
            ApiMethodId::ApiMessagesSetinlinegamescore as i32,
            "ApiMessagesSetinlinegamescore",
        ),
        (
            ApiMethodId::ApiMessagesStartbot as i32,
            "ApiMessagesStartbot",
        ),
        (
            ApiMethodId::ApiMessagesStarthistoryimport as i32,
            "ApiMessagesStarthistoryimport",
        ),
        (
            ApiMethodId::ApiMessagesTogglebotinattachmenu as i32,
            "ApiMessagesTogglebotinattachmenu",
        ),
        (
            ApiMethodId::ApiMessagesTogglenoforwards as i32,
            "ApiMessagesTogglenoforwards",
        ),
        (
            ApiMethodId::ApiMessagesTogglepaidreactionprivacy as i32,
            "ApiMessagesTogglepaidreactionprivacy",
        ),
        (
            ApiMethodId::ApiMessagesTogglepeertranslations as i32,
            "ApiMessagesTogglepeertranslations",
        ),
        (
            ApiMethodId::ApiMessagesTogglestickersets as i32,
            "ApiMessagesTogglestickersets",
        ),
        (
            ApiMethodId::ApiMessagesTogglesuggestedpostapproval as i32,
            "ApiMessagesTogglesuggestedpostapproval",
        ),
        (
            ApiMethodId::ApiMessagesToggletodocompleted as i32,
            "ApiMessagesToggletodocompleted",
        ),
        (
            ApiMethodId::ApiMessagesTranscribeaudio as i32,
            "ApiMessagesTranscribeaudio",
        ),
        (
            ApiMethodId::ApiMessagesTranslatetext as i32,
            "ApiMessagesTranslatetext",
        ),
        (
            ApiMethodId::ApiMessagesUninstallstickerset as i32,
            "ApiMessagesUninstallstickerset",
        ),
        (
            ApiMethodId::ApiMessagesUnpinallmessages as i32,
            "ApiMessagesUnpinallmessages",
        ),
        (
            ApiMethodId::ApiMessagesUpdatesavedreactiontag as i32,
            "ApiMessagesUpdatesavedreactiontag",
        ),
        (
            ApiMethodId::ApiMessagesUploadimportedmedia as i32,
            "ApiMessagesUploadimportedmedia",
        ),
        (
            ApiMethodId::ApiMessagesUploadmedia as i32,
            "ApiMessagesUploadmedia",
        ),
        (
            ApiMethodId::ApiMessagesViewsponsoredmessage as i32,
            "ApiMessagesViewsponsoredmessage",
        ),
        (
            ApiMethodId::ApiMessagesGetstickers as i32,
            "ApiMessagesGetstickers",
        ),
        (
            ApiMethodId::ApiMessagesGetavailableeffects as i32,
            "ApiMessagesGetavailableeffects",
        ),
        (
            ApiMethodId::ApiMessagesGetavailablereactions as i32,
            "ApiMessagesGetavailablereactions",
        ),
        (
            ApiMethodId::ApiMessagesGetattachmenubots as i32,
            "ApiMessagesGetattachmenubots",
        ),
        (
            ApiMethodId::ApiMessagesGetdefaulthistoryttl as i32,
            "ApiMessagesGetdefaulthistoryttl",
        ),
        (
            ApiMethodId::ApiMessagesGetsavedreactiontags as i32,
            "ApiMessagesGetsavedreactiontags",
        ),
        (
            ApiMethodId::ApiMessagesGetmystickers as i32,
            "ApiMessagesGetmystickers",
        ),
        (
            ApiMethodId::ApiMessagesGetemojistickergroups as i32,
            "ApiMessagesGetemojistickergroups",
        ),
        (
            ApiMethodId::ApiMessagesGetemojiurl as i32,
            "ApiMessagesGetemojiurl",
        ),
        (
            ApiMethodId::ApiMessagesGetemojikeywords as i32,
            "ApiMessagesGetemojikeywords",
        ),
        (
            ApiMethodId::ApiMessagesGetemojikeywordsdifference as i32,
            "ApiMessagesGetemojikeywordsdifference",
        ),
        (
            ApiMethodId::ApiMessagesGetemojikeywordslanguages as i32,
            "ApiMessagesGetemojikeywordslanguages",
        ),
        (
            ApiMethodId::ApiMessagesReportspam as i32,
            "ApiMessagesReportspam",
        ),
        (
            ApiMethodId::ApiMessagesRequestencryption as i32,
            "ApiMessagesRequestencryption",
        ),
        (
            ApiMethodId::ApiMessagesAcceptencryption as i32,
            "ApiMessagesAcceptencryption",
        ),
        (
            ApiMethodId::ApiMessagesReportencryptedspam as i32,
            "ApiMessagesReportencryptedspam",
        ),
        (
            ApiMethodId::ApiMessagesGetmessageeditdata as i32,
            "ApiMessagesGetmessageeditdata",
        ),
        (
            ApiMethodId::ApiMessagesGetcommonchats as i32,
            "ApiMessagesGetcommonchats",
        ),
        (
            ApiMethodId::ApiMessagesGetonlines as i32,
            "ApiMessagesGetonlines",
        ),
        (
            ApiMethodId::ApiMessagesGetmessagesreactions as i32,
            "ApiMessagesGetmessagesreactions",
        ),
        (ApiMethodId::ApiMessagesSend as i32, "messages.send"),
        (ApiMethodId::ApiMessagesGetInbox as i32, "messages.getInbox"),
        (ApiMethodId::ApiMessagesAckInbox as i32, "messages.ackInbox"),
    ];

    for (method_id, method_name) in methods {
        let descriptor = find_method_descriptor(method_id)
            .expect("Messages stub method must have a gateway descriptor");
        let handler = match ApiMethodId::try_from(method_id) {
            Ok(ApiMethodId::ApiMessagesSend) => send.take(),
            Ok(ApiMethodId::ApiMessagesGetInbox) => get_inbox.take(),
            Ok(ApiMethodId::ApiMessagesAckInbox) => ack_inbox.take(),
            _ => None,
        }
        .unwrap_or_else(|| Box::new(MessagesNotImplementedHandler::new(method_id, method_name)));
        registry.register(
            MethodMeta {
                method_id,
                name: descriptor.wire_name.to_string(),
                mutating: descriptor.mutating,
                requires_auth: descriptor.requires_auth(),
                revoke_time_limit: None,
            },
            handler,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_test_context(method_id: i32) -> RpcContext {
        RpcContext::builder()
            .connection_id("messages-stub-test-conn".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(1))
            .request_id(1)
            .method_id(method_id)
            .build()
    }

    #[test]
    fn register_messages_stubs_succeeds() {
        let rate_limiter = std::sync::Arc::new(super::super::gateway::RateLimiter::new(
            super::super::gateway::rate_limiter::RateLimitConfig::default(),
        ));
        let mut audit_logger = super::super::gateway::GatewayAuditLogger::new();
        audit_logger.add_sink(std::sync::Arc::new(
            super::super::gateway::audit::InMemoryAuditSink::new(128),
        ));
        let audit_logger = std::sync::Arc::new(audit_logger);

        let mut registry = MethodRegistry::new(rate_limiter, audit_logger);
        register_messages_unsupported_handlers(&mut registry);

        assert!(registry
            .get_meta(ApiMethodId::ApiMessagesAcceptencryption as i32)
            .is_some());
        assert!(registry
            .get_meta(ApiMethodId::ApiMessagesRequestencryption as i32)
            .is_some());
        assert!(registry
            .get_meta(ApiMethodId::ApiMessagesDeletehistory as i32)
            .is_some());
        assert!(registry
            .get_meta(ApiMethodId::ApiMessagesGetunreadreactions as i32)
            .is_some());
        assert!(registry
            .get_meta(ApiMethodId::ApiMessagesViewsponsoredmessage as i32)
            .is_some());
    }

    #[test]
    fn register_messages_stubs_return_explicit_not_implemented() {
        let rate_limiter = std::sync::Arc::new(super::super::gateway::RateLimiter::new(
            super::super::gateway::rate_limiter::RateLimitConfig::default(),
        ));
        let mut audit_logger = super::super::gateway::GatewayAuditLogger::new();
        audit_logger.add_sink(std::sync::Arc::new(
            super::super::gateway::audit::InMemoryAuditSink::new(128),
        ));
        let audit_logger = std::sync::Arc::new(audit_logger);

        let mut registry = MethodRegistry::new(rate_limiter, audit_logger);
        register_messages_unsupported_handlers(&mut registry);

        let mut method_ids = registry.method_ids();
        method_ids.sort_unstable();
        for method_id in method_ids {
            let context = build_test_context(method_id);
            let result = registry.handle_request(&context, method_id, &[]);
            assert!(
                matches!(result, Err(ProtocolError::RpcError { code: 501, .. })),
                "messages method {} must fail explicitly until a real handler is registered",
                method_id
            );
        }
    }

    #[test]
    fn messages_stub_metadata_marks_writes_as_mutating() {
        let rate_limiter = std::sync::Arc::new(super::super::gateway::RateLimiter::new(
            super::super::gateway::rate_limiter::RateLimitConfig::default(),
        ));
        let audit_logger = std::sync::Arc::new(super::super::gateway::GatewayAuditLogger::new());
        let mut registry = MethodRegistry::new(rate_limiter, audit_logger);
        register_messages_unsupported_handlers(&mut registry);

        assert!(
            registry
                .get_meta(ApiMethodId::ApiMessagesSavedraft as i32)
                .expect("save draft metadata")
                .mutating
        );
    }
}
