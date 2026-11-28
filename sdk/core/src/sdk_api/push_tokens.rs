use std::collections::{BTreeMap, HashMap};

use im_protocol::protocol::{
    AccountRegisterDeviceRequest, AccountRegisterDeviceResponse, AccountUnregisterDeviceRequest,
    AccountUnregisterDeviceResponse, ApiMethodId,
};
use zeroize::Zeroizing;

use super::SdkApi;
use crate::errors::{Result, SdkError};
use crate::wire2_config::EnvelopeSyncScope;

/// Channel and environment of a standard host notification token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PushTokenProvider {
    Apns,
    ApnsSandbox,
    Fcm,
    Harmony,
}

impl PushTokenProvider {
    /// Returns the protocol type shared by registration and unregistration.
    fn token_type(self) -> i32 {
        match self {
            Self::Apns | Self::ApnsSandbox => 1,
            Self::Fcm => 2,
            Self::Harmony => 13,
        }
    }
}

struct RegisteredPushToken {
    token: Zeroizing<String>,
    version: u64,
}

/// Holds only the committed tokens for each authenticated identity in this runtime.
#[derive(Default)]
pub(super) struct PushTokens(
    HashMap<EnvelopeSyncScope, BTreeMap<PushTokenProvider, RegisteredPushToken>>,
);

impl SdkApi {
    /// Registers a standard push token for the authenticated device.
    ///
    /// A successful response replaces the token tracked for that provider and environment.
    /// Logout uses the returned endpoint version to remove the binding.
    pub async fn register_push_token(
        &self,
        provider: PushTokenProvider,
        token: String,
    ) -> Result<()> {
        self.register_push_token_with_scope(provider, token, false)
            .await
    }

    /// Registers a host token for the server-verified active accounts on this device.
    pub async fn register_host_push_token(
        &self,
        provider: PushTokenProvider,
        token: String,
    ) -> Result<()> {
        self.register_push_token_with_scope(provider, token, true)
            .await
    }

    /// Shares validation and RPC transport between the individual and host flows.
    async fn register_push_token_with_scope(
        &self,
        provider: PushTokenProvider,
        token: String,
        use_verified_device_owners: bool,
    ) -> Result<()> {
        self.ensure_initialized()?;
        let token = Zeroizing::new(token);
        if token.trim().is_empty() {
            return Err(SdkError::invalid_input("push token cannot be empty"));
        }

        let mut push_tokens = self.push_tokens.lock().await;
        let scope = self.push_token_scope("register_push_token")?;
        let expected_version = if use_verified_device_owners {
            None
        } else {
            push_tokens
                .0
                .get(&scope)
                .and_then(|providers| providers.get(&provider))
                .filter(|previous| previous.token.as_str() == token.as_str())
                .map(|previous| previous.version)
        };
        let request = AccountRegisterDeviceRequest {
            token_type: provider.token_type(),
            token: token.to_string(),
            app_sandbox: provider == PushTokenProvider::ApnsSandbox,
            expected_version,
            use_verified_device_owners,
            ..Default::default()
        };
        let response: AccountRegisterDeviceResponse = self
            .call_rpc_with_response(
                "register_push_token",
                ApiMethodId::ApiAccountRegisterdevice as i32,
                &request,
            )
            .await?;
        self.verify_push_token_scope(&scope, "register_push_token")?;
        let version = response
            .endpoint_version
            .filter(|version| response.result && *version > 0)
            .ok_or_else(|| {
                SdkError::Serialization("invalid push token registration response".into())
            })?;
        tracing::debug!(
            app_id = scope.app_id,
            ?provider,
            version,
            "IM push token registered"
        );
        if !use_verified_device_owners {
            push_tokens
                .0
                .entry(scope)
                .or_default()
                .insert(provider, RegisteredPushToken { token, version });
        }
        Ok(())
    }

    /// Removes the authenticated account's current device tokens while keeping its authority live.
    pub async fn unregister_current_device_push_tokens(&self) -> Result<()> {
        self.ensure_initialized()?;
        let mut tokens = self.push_tokens.lock().await;
        self.unregister_host_push_tokens_for_logout(&mut tokens)
            .await
    }

    /// Removes current server-side relations for this login even after another account rotates the token.
    pub(super) async fn unregister_host_push_tokens_for_logout(
        &self,
        push_tokens: &mut PushTokens,
    ) -> Result<()> {
        let scope = self.push_token_scope("logout")?;
        let request = AccountUnregisterDeviceRequest {
            unregister_current_device: true,
            ..Default::default()
        };
        let response: AccountUnregisterDeviceResponse = self
            .call_rpc_with_response(
                "unregister_host_push_tokens",
                ApiMethodId::ApiAccountUnregisterdevice as i32,
                &request,
            )
            .await?;
        self.verify_push_token_scope(&scope, "logout")?;
        push_tokens.0.remove(&scope);
        tracing::debug!(
            app_id = scope.app_id,
            removed = response.result,
            "IM host push tokens unregistered"
        );
        Ok(())
    }

    /// Removes this login's registered tokens before invalidating its RPC authorization.
    pub(super) async fn unregister_push_tokens_for_logout(
        &self,
        push_tokens: &mut PushTokens,
    ) -> Result<()> {
        if push_tokens.0.is_empty() {
            return Ok(());
        }
        let scope = self.push_token_scope("logout")?;
        let Some(providers) = push_tokens.0.get_mut(&scope) else {
            return Ok(());
        };
        while let Some((&provider, registration)) = providers.first_key_value() {
            let request = AccountUnregisterDeviceRequest {
                token_type: provider.token_type(),
                token: registration.token.to_string(),
                expected_version: Some(registration.version),
                ..Default::default()
            };
            // A successful false response means the authenticated binding is already absent.
            let _: AccountUnregisterDeviceResponse = self
                .call_rpc_with_response(
                    "unregister_push_token",
                    ApiMethodId::ApiAccountUnregisterdevice as i32,
                    &request,
                )
                .await?;
            self.verify_push_token_scope(&scope, "logout")?;
            providers.remove(&provider);
            tracing::debug!(
                app_id = scope.app_id,
                ?provider,
                "IM push token unregistered"
            );
        }
        push_tokens.0.remove(&scope);
        Ok(())
    }

    /// Reads the live Wire2 identity for a token mutation.
    fn push_token_scope(&self, operation: &'static str) -> Result<EnvelopeSyncScope> {
        let scope = self.rpc(operation)?.envelope_sync_scope().ok_or_else(|| {
            SdkError::Auth("push tokens require an authenticated Wire2 session".into())
        })?;
        scope.validate(if self.app_id == 0 {
            scope.app_id
        } else {
            self.app_id
        })?;
        Ok(scope)
    }

    /// Checks that a response still belongs to the identity that started its operation.
    fn verify_push_token_scope(
        &self,
        expected: &EnvelopeSyncScope,
        operation: &'static str,
    ) -> Result<()> {
        if &self.push_token_scope(operation)? != expected {
            return Err(SdkError::Auth(
                "authenticated Wire2 identity changed during push token operation".into(),
            ));
        }
        Ok(())
    }
}
