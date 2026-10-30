//! Focused tests for `PermissionIntegrator` public API.
//!
//! This module is intentionally separate from `permission_integrator.rs` to
//! ensure cross-module visibility and runtime wiring stay stable.

#[cfg(test)]
mod tests {
    use crate::messaging::models::{Message, MessageTarget, MessageType};
    use crate::messaging::permission_integrator::{
        PermissionIntegrator, PermissionIntegratorConfig,
    };
    use crate::services::message_auth::MessageAuthService;
    use casbin::CoreApi;
    use chrono::Utc;
    use std::sync::Arc;
    use uuid::Uuid;

    async fn create_integrator() -> PermissionIntegrator {
        let model_text = r#"
            [request_definition]
            r = sub, obj, act

            [policy_definition]
            p = sub, obj, act

            [policy_effect]
            e = some(where (p.eft == allow))

            [matchers]
            m = r.sub == p.sub && r.obj == p.obj && r.act == p.act
        "#;

        let model = casbin::DefaultModel::from_str(model_text)
            .await
            .expect("failed to build casbin model");
        let enforcer = Arc::new(
            casbin::Enforcer::new(model, casbin::MemoryAdapter::default())
                .await
                .expect("failed to build casbin enforcer"),
        );
        let message_auth_service = Arc::new(MessageAuthService::new(enforcer));

        PermissionIntegrator::new_for_testing(
            PermissionIntegratorConfig::default(),
            message_auth_service,
        )
        .await
        .expect("failed to create permission integrator")
    }

    fn build_message(
        sender: Option<i64>,
        target: MessageTarget,
        message_type: MessageType,
        required_permissions: Vec<String>,
    ) -> Message {
        Message {
            id: Uuid::new_v4(),
            message_type,
            sender,
            target,
            content: "test payload".to_string(),
            timestamp: Utc::now(),
            required_permissions,
        }
    }

    #[tokio::test]
    async fn system_message_bypass_is_enabled_by_default() {
        let integrator = create_integrator().await;
        let message = build_message(
            None,
            MessageTarget::Broadcast,
            MessageType::Notification,
            vec![],
        );

        let result = integrator
            .validate_message_permissions(&message)
            .await
            .expect("validation should not error");

        assert!(result.allowed);
        assert_eq!(
            result.context.get("bypass_reason"),
            Some(&"system_message".to_string())
        );
    }

    #[tokio::test]
    async fn user_target_message_passes_with_complete_permissions() {
        let integrator = create_integrator().await;
        let sender_id = 1001i64;
        let target_id = 1002i64;

        integrator
            .add_permission_policy(sender_id, "message:send:user", "send")
            .await
            .expect("add sender target permission");
        integrator
            .add_permission_policy(sender_id, "message:send:notification", "send")
            .await
            .expect("add sender type permission");
        integrator
            .add_permission_policy(sender_id, "message:direct", "send")
            .await
            .expect("add direct send permission");
        integrator
            .add_permission_policy(target_id, "message:direct", "receive")
            .await
            .expect("add direct receive permission");
        integrator
            .add_permission_policy(sender_id, "account:active", "status")
            .await
            .expect("add strict mode permission");
        integrator
            .add_permission_policy(sender_id, "admin:feature", "access")
            .await
            .expect("add required permission");

        let message = build_message(
            Some(sender_id),
            MessageTarget::User(target_id),
            MessageType::Notification,
            vec!["admin:feature".to_string()],
        );

        let result = integrator
            .validate_message_permissions(&message)
            .await
            .expect("validation should not error");

        assert!(result.allowed);
        assert_eq!(
            result.context.get("sender_id"),
            Some(&sender_id.to_string())
        );
    }

    #[tokio::test]
    async fn strict_mode_denies_when_account_not_active() {
        let integrator = create_integrator().await;
        let sender_id = 1003i64;
        let target_id = 1004i64;

        integrator
            .add_permission_policy(sender_id, "message:send:user", "send")
            .await
            .expect("add sender target permission");
        integrator
            .add_permission_policy(sender_id, "message:send:notification", "send")
            .await
            .expect("add sender type permission");
        integrator
            .add_permission_policy(sender_id, "message:direct", "send")
            .await
            .expect("add direct send permission");
        integrator
            .add_permission_policy(target_id, "message:direct", "receive")
            .await
            .expect("add direct receive permission");

        let message = build_message(
            Some(sender_id),
            MessageTarget::User(target_id),
            MessageType::Notification,
            vec![],
        );

        let result = integrator
            .validate_message_permissions(&message)
            .await
            .expect("validation should not error");

        assert!(!result.allowed);
        assert_eq!(
            result.denial_reason,
            Some("User account is not active".to_string())
        );
    }

    #[tokio::test]
    async fn permission_store_add_remove_roundtrip() {
        let integrator = create_integrator().await;
        let user_id = 1005i64;

        let added = integrator
            .add_permission_policy(user_id, "feature:alpha", "use")
            .await
            .expect("add permission");
        assert!(added);

        let permissions = integrator
            .get_user_permissions(user_id)
            .await
            .expect("get permissions");
        assert_eq!(permissions.len(), 1);
        assert!(permissions[0].contains("feature:alpha:use"));

        let removed = integrator
            .remove_permission_policy(user_id, "feature:alpha", "use")
            .await
            .expect("remove permission");
        assert!(removed);
    }
}
