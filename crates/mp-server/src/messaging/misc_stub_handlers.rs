//! Native registration for miscellaneous compatibility fallbacks.

use super::gateway::{method_descriptor::find_method_descriptor, method_registry::MethodRegistry};

#[cfg(test)]
use im_protocol::protocol::ApiMethodId;

#[cfg(test)]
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

#[cfg(test)]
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

/// Registers miscellaneous fallbacks with the platform metadata.
pub fn register_misc_unsupported_handlers(registry: &mut MethodRegistry) {
    register_misc_unsupported_handlers_except(registry, &[]);
}

/// Leaves selected routes for their native owner and preserves registration ownership.
pub fn register_misc_unsupported_handlers_except(
    registry: &mut MethodRegistry,
    skipped_method_ids: &[i32],
) {
    mp_im::protocol::fallback::register_misc(
        |id| find_method_descriptor(id).copied(),
        |meta, handler| registry.register(meta, handler),
        skipped_method_ids,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::server::rpc::RpcHandler;
    use im_protocol::{ProtocolError, RpcContext};
    use mp_im::protocol::fallback::UnavailableRpcHandler as MiscNotImplementedHandler;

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
            .filter(|descriptor| {
                !mp_im::protocol::RETIRED_UPSTREAM_METHODS.contains(&(descriptor.method_id as u32))
            })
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
