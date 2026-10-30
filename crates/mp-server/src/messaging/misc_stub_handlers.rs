use std::time::Duration;

use super::gateway::method_descriptor::find_method_descriptor;
use super::gateway::method_registry::{MethodMeta, MethodRegistry};
use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::ApiMethodId;
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use prost::Message;

pub(crate) struct MiscNotImplementedHandler {
    method_id: i32,
    method_name: &'static str,
}

impl MiscNotImplementedHandler {
    pub(crate) fn new(method_id: i32, method_name: &'static str) -> Self {
        Self {
            method_id,
            method_name,
        }
    }
}

impl RpcHandler for MiscNotImplementedHandler {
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

fn is_public_bootstrap_method(method_id: i32) -> bool {
    matches!(
        method_id,
        x if x == ApiMethodId::ApiHelpGetconfig as i32
            || x == ApiMethodId::ApiHelpGetdcoptions as i32
    )
}

fn is_help_mutating(method_id: i32) -> bool {
    matches!(
        method_id,
        x if x == ApiMethodId::ApiHelpAccepttermsofservice as i32
            || x == ApiMethodId::ApiHelpDismisssuggestion as i32
            || x == ApiMethodId::ApiHelpEdituserinfo as i32
            || x == ApiMethodId::ApiHelpHidepromodata as i32
            || x == ApiMethodId::ApiHelpSaveapplog as i32
            || x == ApiMethodId::ApiHelpSetbotupdatesstatus as i32
    )
}

fn is_misc_mutating(method_id: i32) -> bool {
    is_help_mutating(method_id)
        || matches!(
            method_id,
            x if x == ApiMethodId::ApiChatCreate as i32
                || x == ApiMethodId::ApiChatDelete as i32
                || x == ApiMethodId::ApiChatUpdateSettings as i32
                || x == ApiMethodId::ApiChatlistsDeleteexportedinvite as i32
                || x == ApiMethodId::ApiChatlistsEditexportedinvite as i32
                || x == ApiMethodId::ApiChatlistsExportchatlistinvite as i32
                || x == ApiMethodId::ApiChatlistsHidechatlistupdates as i32
                || x == ApiMethodId::ApiChatlistsJoinchatlistinvite as i32
                || x == ApiMethodId::ApiChatlistsJoinchatlistupdates as i32
                || x == ApiMethodId::ApiChatlistsLeavechatlist as i32
                || x == ApiMethodId::ApiAccountCancelpasswordemail as i32
                || x == ApiMethodId::ApiAccountChangeauthorizationsettings as i32
                || x == ApiMethodId::ApiAccountDeclinepasswordreset as i32
                || x == ApiMethodId::ApiAccountInvalidatesignincodes as i32
                || x == ApiMethodId::ApiAccountRegisterdevice as i32
                || x == ApiMethodId::ApiAccountResetpassword as i32
                || x == ApiMethodId::ApiAccountUnregisterdevice as i32
        )
}

pub fn register_misc_unsupported_handlers(registry: &mut MethodRegistry) {
    register_misc_unsupported_handlers_except(registry, &[]);
}

/// Register misc fallback handlers while leaving selected routes for a real owner.
pub fn register_misc_unsupported_handlers_except(
    registry: &mut MethodRegistry,
    skipped_method_ids: &[i32],
) {
    let methods: Vec<(i32, &'static str)> = vec![
        (
            ApiMethodId::ApiAccountCancelpasswordemail as i32,
            "ApiAccountCancelpasswordemail",
        ),
        (
            ApiMethodId::ApiAccountChangeauthorizationsettings as i32,
            "ApiAccountChangeauthorizationsettings",
        ),
        (
            ApiMethodId::ApiAccountDeclinepasswordreset as i32,
            "ApiAccountDeclinepasswordreset",
        ),
        (
            ApiMethodId::ApiAccountGetnotifyexceptions as i32,
            "ApiAccountGetnotifyexceptions",
        ),
        (
            ApiMethodId::ApiAccountInvalidatesignincodes as i32,
            "ApiAccountInvalidatesignincodes",
        ),
        (
            ApiMethodId::ApiAccountRegisterdevice as i32,
            "ApiAccountRegisterdevice",
        ),
        (
            ApiMethodId::ApiAccountResetpassword as i32,
            "ApiAccountResetpassword",
        ),
        (
            ApiMethodId::ApiAccountUnregisterdevice as i32,
            "ApiAccountUnregisterdevice",
        ),
        (ApiMethodId::ApiChatCreate as i32, "ApiChatCreate"),
        (ApiMethodId::ApiChatDelete as i32, "ApiChatDelete"),
        (
            ApiMethodId::ApiChatUpdateSettings as i32,
            "ApiChatUpdateSettings",
        ),
        (
            ApiMethodId::ApiChatlistsCheckchatlistinvite as i32,
            "ApiChatlistsCheckchatlistinvite",
        ),
        (
            ApiMethodId::ApiChatlistsDeleteexportedinvite as i32,
            "ApiChatlistsDeleteexportedinvite",
        ),
        (
            ApiMethodId::ApiChatlistsEditexportedinvite as i32,
            "ApiChatlistsEditexportedinvite",
        ),
        (
            ApiMethodId::ApiChatlistsExportchatlistinvite as i32,
            "ApiChatlistsExportchatlistinvite",
        ),
        (
            ApiMethodId::ApiChatlistsGetchatlistupdates as i32,
            "ApiChatlistsGetchatlistupdates",
        ),
        (
            ApiMethodId::ApiChatlistsGetexportedinvites as i32,
            "ApiChatlistsGetexportedinvites",
        ),
        (
            ApiMethodId::ApiChatlistsGetleavechatlistsuggestions as i32,
            "ApiChatlistsGetleavechatlistsuggestions",
        ),
        (
            ApiMethodId::ApiChatlistsHidechatlistupdates as i32,
            "ApiChatlistsHidechatlistupdates",
        ),
        (
            ApiMethodId::ApiChatlistsJoinchatlistinvite as i32,
            "ApiChatlistsJoinchatlistinvite",
        ),
        (
            ApiMethodId::ApiChatlistsJoinchatlistupdates as i32,
            "ApiChatlistsJoinchatlistupdates",
        ),
        (
            ApiMethodId::ApiChatlistsLeavechatlist as i32,
            "ApiChatlistsLeavechatlist",
        ),
        (
            ApiMethodId::ApiHelpAccepttermsofservice as i32,
            "ApiHelpAccepttermsofservice",
        ),
        (
            ApiMethodId::ApiHelpDismisssuggestion as i32,
            "ApiHelpDismisssuggestion",
        ),
        (
            ApiMethodId::ApiHelpEdituserinfo as i32,
            "ApiHelpEdituserinfo",
        ),
        (ApiMethodId::ApiHelpGetconfig as i32, "ApiHelpGetconfig"),
        (
            ApiMethodId::ApiHelpGetappconfig as i32,
            "ApiHelpGetappconfig",
        ),
        (
            ApiMethodId::ApiHelpGetappupdate as i32,
            "ApiHelpGetappupdate",
        ),
        (
            ApiMethodId::ApiHelpGetdeeplinkinfo as i32,
            "ApiHelpGetdeeplinkinfo",
        ),
        (
            ApiMethodId::ApiHelpGetcountrieslist as i32,
            "ApiHelpGetcountrieslist",
        ),
        (
            ApiMethodId::ApiHelpGetcdnconfig as i32,
            "ApiHelpGetcdnconfig",
        ),
        (
            ApiMethodId::ApiHelpGetinvitetext as i32,
            "ApiHelpGetinvitetext",
        ),
        (
            ApiMethodId::ApiHelpGetnearestdc as i32,
            "ApiHelpGetnearestdc",
        ),
        (
            ApiMethodId::ApiHelpGetpassportconfig as i32,
            "ApiHelpGetpassportconfig",
        ),
        (
            ApiMethodId::ApiHelpGetpeercolors as i32,
            "ApiHelpGetpeercolors",
        ),
        (
            ApiMethodId::ApiHelpGetpeerprofilecolors as i32,
            "ApiHelpGetpeerprofilecolors",
        ),
        (
            ApiMethodId::ApiHelpGetpremiumpromo as i32,
            "ApiHelpGetpremiumpromo",
        ),
        (
            ApiMethodId::ApiHelpGetpromodata as i32,
            "ApiHelpGetpromodata",
        ),
        (
            ApiMethodId::ApiHelpGetrecentmeurls as i32,
            "ApiHelpGetrecentmeurls",
        ),
        (ApiMethodId::ApiHelpGetsupport as i32, "ApiHelpGetsupport"),
        (
            ApiMethodId::ApiHelpGetsupportname as i32,
            "ApiHelpGetsupportname",
        ),
        (
            ApiMethodId::ApiHelpGettermsofserviceupdate as i32,
            "ApiHelpGettermsofserviceupdate",
        ),
        (
            ApiMethodId::ApiHelpGettimezoneslist as i32,
            "ApiHelpGettimezoneslist",
        ),
        (
            ApiMethodId::ApiHelpGetdcoptions as i32,
            "ApiHelpGetdcoptions",
        ),
        (
            ApiMethodId::ApiHelpHidepromodata as i32,
            "ApiHelpHidepromodata",
        ),
        (ApiMethodId::ApiHelpSaveapplog as i32, "ApiHelpSaveapplog"),
        (
            ApiMethodId::ApiHelpSetbotupdatesstatus as i32,
            "ApiHelpSetbotupdatesstatus",
        ),
        (
            ApiMethodId::ApiLangpackGetlangpack as i32,
            "ApiLangpackGetlangpack",
        ),
        (
            ApiMethodId::ApiLangpackGetstrings as i32,
            "ApiLangpackGetstrings",
        ),
        (
            ApiMethodId::ApiLangpackGetdifference as i32,
            "ApiLangpackGetdifference",
        ),
        (
            ApiMethodId::ApiLangpackGetlanguages as i32,
            "ApiLangpackGetlanguages",
        ),
        (
            ApiMethodId::ApiLangpackGetlanguage as i32,
            "ApiLangpackGetlanguage",
        ),
        (ApiMethodId::ApiChatGetList as i32, "ApiChatGetList"),
        (
            ApiMethodId::ApiAccountReportpeer as i32,
            "ApiAccountReportpeer",
        ),
        (
            ApiMethodId::ApiAccountReportprofilephoto as i32,
            "ApiAccountReportprofilephoto",
        ),
        (ApiMethodId::ApiHelpGetuserinfo as i32, "ApiHelpGetuserinfo"),
    ];

    for (method_id, method_name) in methods {
        if skipped_method_ids.contains(&method_id) {
            continue;
        }
        let descriptor = find_method_descriptor(method_id)
            .unwrap_or_else(|| panic!("missing manifest descriptor for misc method {method_id}"));
        let handler: Box<dyn RpcHandler> =
            Box::new(MiscNotImplementedHandler::new(method_id, method_name));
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
            .connection_id("misc-stub-test-conn".to_string())
            .session_id(1)
            .device_id(1)
            .user_id(Some(1))
            .request_id(1)
            .method_id(method_id)
            .build()
    }

    #[test]
    fn misc_stub_handler_returns_not_implemented() {
        let handler = MiscNotImplementedHandler::new(
            ApiMethodId::ApiUploadGetcdnfile as i32,
            "ApiUploadGetcdnfile",
        );
        let context = build_test_context(ApiMethodId::ApiUploadGetcdnfile as i32);
        let result = handler.handle(&context, &[]);
        assert!(matches!(
            result,
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }

    #[test]
    fn register_misc_stubs_succeeds() {
        let rate_limiter = std::sync::Arc::new(super::super::gateway::RateLimiter::new(
            super::super::gateway::rate_limiter::RateLimitConfig::default(),
        ));
        let mut audit_logger = super::super::gateway::GatewayAuditLogger::new();
        audit_logger.add_sink(std::sync::Arc::new(
            super::super::gateway::audit::InMemoryAuditSink::new(128),
        ));
        let audit_logger = std::sync::Arc::new(audit_logger);

        let mut registry = MethodRegistry::new(rate_limiter, audit_logger);
        register_misc_unsupported_handlers(&mut registry);

        assert!(registry
            .get_meta(ApiMethodId::ApiAccountCancelpasswordemail as i32)
            .is_some());
        assert!(registry
            .get_meta(ApiMethodId::ApiHelpGetconfig as i32)
            .is_some());
    }

    #[test]
    fn register_misc_stubs_can_leave_device_token_routes_unclaimed() {
        let mut registry = MethodRegistry::new(
            std::sync::Arc::new(super::super::gateway::RateLimiter::new(
                super::super::gateway::rate_limiter::RateLimitConfig::default(),
            )),
            std::sync::Arc::new(super::super::gateway::GatewayAuditLogger::new()),
        );
        register_misc_unsupported_handlers_except(
            &mut registry,
            &[
                ApiMethodId::ApiAccountRegisterdevice as i32,
                ApiMethodId::ApiAccountUnregisterdevice as i32,
            ],
        );

        assert!(registry
            .get_meta(ApiMethodId::ApiAccountRegisterdevice as i32)
            .is_none());
        assert!(registry
            .get_meta(ApiMethodId::ApiAccountUnregisterdevice as i32)
            .is_none());
        assert!(registry
            .get_meta(ApiMethodId::ApiAccountResetpassword as i32)
            .is_some());
    }

    #[test]
    fn incomplete_chat_writes_are_classified_as_mutating_misc_stubs() {
        assert!(is_misc_mutating(ApiMethodId::ApiChatDelete as i32));
        assert!(is_misc_mutating(ApiMethodId::ApiChatUpdateSettings as i32));
    }

    #[test]
    fn incomplete_chat_writes_are_explicitly_unsupported() {
        let mut registry = MethodRegistry::new(
            std::sync::Arc::new(super::super::gateway::RateLimiter::new(
                super::super::gateway::rate_limiter::RateLimitConfig::default(),
            )),
            std::sync::Arc::new(super::super::gateway::GatewayAuditLogger::new()),
        );
        register_misc_unsupported_handlers(&mut registry);

        for method_id in [
            ApiMethodId::ApiChatDelete as i32,
            ApiMethodId::ApiChatUpdateSettings as i32,
        ] {
            assert!(registry.get_meta(method_id).is_some(), "method {method_id}");
            assert!(matches!(
                registry.handle_request(&build_test_context(method_id), method_id, &[]),
                Err(ProtocolError::RpcError { code: 501, .. })
            ));
        }
    }

    #[test]
    fn help_configuration_routes_are_fixed_and_explicitly_unsupported() {
        let mut registry = MethodRegistry::new(
            std::sync::Arc::new(super::super::gateway::RateLimiter::new(
                super::super::gateway::rate_limiter::RateLimitConfig::default(),
            )),
            std::sync::Arc::new(super::super::gateway::GatewayAuditLogger::new()),
        );
        register_misc_unsupported_handlers(&mut registry);

        for (method_id, wire_name) in [
            (ApiMethodId::ApiHelpGetconfig as i32, "help.getConfig"),
            (ApiMethodId::ApiHelpGetappconfig as i32, "help.getAppConfig"),
            (ApiMethodId::ApiHelpGetappupdate as i32, "help.getAppUpdate"),
            (
                ApiMethodId::ApiHelpGetdeeplinkinfo as i32,
                "help.getDeepLinkInfo",
            ),
            (
                ApiMethodId::ApiHelpGetcountrieslist as i32,
                "help.getCountriesList",
            ),
            (ApiMethodId::ApiHelpGetcdnconfig as i32, "help.getCdnConfig"),
            (
                ApiMethodId::ApiHelpGetinvitetext as i32,
                "help.getInviteText",
            ),
            (ApiMethodId::ApiHelpGetnearestdc as i32, "help.getNearestDc"),
            (
                ApiMethodId::ApiHelpGetpassportconfig as i32,
                "help.getPassportConfig",
            ),
            (
                ApiMethodId::ApiHelpGetpeercolors as i32,
                "help.getPeerColors",
            ),
            (
                ApiMethodId::ApiHelpGetpeerprofilecolors as i32,
                "help.getPeerProfileColors",
            ),
            (
                ApiMethodId::ApiHelpGetpremiumpromo as i32,
                "help.getPremiumPromo",
            ),
            (ApiMethodId::ApiHelpGetpromodata as i32, "help.getPromoData"),
            (
                ApiMethodId::ApiHelpGetrecentmeurls as i32,
                "help.getRecentMeUrls",
            ),
            (ApiMethodId::ApiHelpGetsupport as i32, "help.getSupport"),
            (
                ApiMethodId::ApiHelpGetsupportname as i32,
                "help.getSupportName",
            ),
            (
                ApiMethodId::ApiHelpGettermsofserviceupdate as i32,
                "help.getTermsOfServiceUpdate",
            ),
            (
                ApiMethodId::ApiHelpGettimezoneslist as i32,
                "help.getTimezonesList",
            ),
            (ApiMethodId::ApiHelpGetdcoptions as i32, "help.getDcOptions"),
        ] {
            assert_eq!(
                registry.get_meta(method_id).expect("registered").name,
                wire_name
            );
            assert!(matches!(
                registry.handle_request(
                    &build_test_context(method_id),
                    method_id,
                    b"malformed support payload"
                ),
                Err(ProtocolError::RpcError { code: 501, .. })
            ));
        }
    }

    #[test]
    fn register_misc_stubs_reject_unimplemented_methods() {
        let rate_limiter = std::sync::Arc::new(super::super::gateway::RateLimiter::new(
            super::super::gateway::rate_limiter::RateLimitConfig::default(),
        ));
        let mut audit_logger = super::super::gateway::GatewayAuditLogger::new();
        audit_logger.add_sink(std::sync::Arc::new(
            super::super::gateway::audit::InMemoryAuditSink::new(128),
        ));
        let audit_logger = std::sync::Arc::new(audit_logger);

        let mut registry = MethodRegistry::new(rate_limiter, audit_logger);
        register_misc_unsupported_handlers(&mut registry);

        let mut method_ids = registry.method_ids();
        method_ids.sort_unstable();
        for method_id in method_ids {
            let result = registry.handle_request(&build_test_context(method_id), method_id, &[]);
            assert!(
                matches!(result, Err(ProtocolError::RpcError { code: 501, .. })),
                "misc method {method_id} must fail closed as unsupported"
            );
        }
    }

    #[test]
    fn combined_stub_registrars_cover_every_catalogued_unsupported_method_once() {
        use super::super::gateway::method_descriptor::{ImplementationStatus, METHOD_DESCRIPTORS};

        let mut registry = MethodRegistry::new(
            std::sync::Arc::new(super::super::gateway::RateLimiter::new(
                super::super::gateway::rate_limiter::RateLimitConfig::default(),
            )),
            std::sync::Arc::new(super::super::gateway::GatewayAuditLogger::new()),
        );
        super::super::messages_stub_handlers::register_messages_unsupported_handlers(&mut registry);
        register_misc_unsupported_handlers(&mut registry);

        let mut expected = METHOD_DESCRIPTORS
            .iter()
            .filter(|descriptor| descriptor.status == ImplementationStatus::Unsupported)
            .filter(|descriptor| descriptor.method_id != ApiMethodId::ApiInitconnection as i32)
            .map(|descriptor| descriptor.method_id)
            .collect::<Vec<_>>();
        expected.sort_unstable();

        let mut actual = registry.method_ids();
        actual.sort_unstable();
        assert_eq!(
            actual, expected,
            "fallback registration must match the manifest exactly"
        );

        for method_id in actual {
            assert!(matches!(
                registry.handle_request(&build_test_context(method_id), method_id, &[]),
                Err(ProtocolError::RpcError { code: 501, .. })
            ));
        }
    }
}
