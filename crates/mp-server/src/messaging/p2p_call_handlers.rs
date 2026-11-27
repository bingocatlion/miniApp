//! P2P WebRTC call helper RPC handlers.
//!
//! The Backend only handles authenticated control-plane data here: ICE server
//! config and opaque encrypted call signals. Media negotiation stays in SDKs.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    ApiMethodId, P2pCallAcceptRequest, P2pCallAcceptResponse, P2pCallGetIceServersRequest,
    P2pCallGetIceServersResponse, P2pCallGetStateRequest, P2pCallGetStateResponse,
    P2pCallHangupRequest, P2pCallHangupResponse, P2pCallRejectRequest, P2pCallRejectResponse,
    P2pCallRequestRequest, P2pCallRequestResponse, P2pCallSendSignalRequest,
    P2pCallSendSignalResponse, P2pCallSignal,
};
use im_protocol::rpc_context::RpcContext;
use im_protocol::server::rpc::RpcHandler;
use prost::Message;
use tracing::debug;

use crate::messaging::gateway::method_registry::{MethodMeta, MethodRegistry};
use crate::p2p::call::{
    call_counterpart_devices, target_identity, CallTermination, P2pCallError, P2pCallService,
    P2pCallStateStore,
};
use crate::p2p::mailbox::P2pMailboxStore;
use crate::p2p::peer_certificate::{self, P2pCallCertificateAuthority};

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn block_on_call<F, T>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = Result<T, P2pCallError>> + Send,
    T: Send,
{
    block_on_call_protocol(async { future.await.map_err(map_call_error) })
}

/// Bridges the synchronous RPC registry to async signaling dependencies.
fn block_on_call_protocol<F, T>(future: F) -> ProtocolResult<T>
where
    F: Future<Output = ProtocolResult<T>> + Send,
    T: Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| ProtocolError::InternalError(format!("runtime build failed: {}", e)))?;

        runtime.block_on(future)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(ProtocolError::InternalError(
                "p2p call runtime bridge thread panicked".to_string(),
            )),
        }
    } else {
        run()
    }
}

fn map_call_error(error: P2pCallError) -> ProtocolError {
    match error {
        P2pCallError::InvalidRequest(message) => ProtocolError::RpcError { code: 400, message },
        P2pCallError::Forbidden(message) => ProtocolError::RpcError { code: 403, message },
        P2pCallError::NotFound(message) => ProtocolError::RpcError { code: 404, message },
        P2pCallError::Storage(message) => ProtocolError::InternalError(message),
    }
}

fn decode_request<T>(params: &[u8]) -> ProtocolResult<T>
where
    T: Message + Default,
{
    T::decode(params).map_err(|e| ProtocolError::DecodingError(e.to_string()))
}

/// Resolves the call app and enforces the app assigned to a platform-authenticated connection.
fn context_app_id(context: &RpcContext, requested_app_id: i64) -> ProtocolResult<i64> {
    let app_id = if requested_app_id != 0 {
        requested_app_id
    } else {
        context
            .app_id()
            .filter(|value| *value != 0)
            .unwrap_or_else(crate::config::get_default_app_id)
    };
    crate::messaging::tenant_app_scope::enforce_platform_app(context, app_id)?;
    if app_id == 0 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "app_id must be non-zero".to_string(),
        });
    }
    Ok(app_id)
}

fn authorize_account(context: &RpcContext, account_id: i64) -> ProtocolResult<()> {
    if context.user_id() != Some(account_id) {
        return Err(ProtocolError::RpcError {
            code: 403,
            message: "call account does not match authenticated context".to_string(),
        });
    }
    Ok(())
}

fn authorize_sender_device(
    context: &RpcContext,
    account_id: i64,
    device_id: i64,
) -> ProtocolResult<()> {
    authorize_account(context, account_id)?;
    if context.device_id() != device_id {
        return Err(ProtocolError::RpcError {
            code: 403,
            message: "call sender device does not match authenticated context".to_string(),
        });
    }
    Ok(())
}

/// RPC handler for the `p2p.call.*` API group.
pub struct P2pCallMethodHandler<S, C>
where
    S: P2pMailboxStore,
    C: P2pCallStateStore,
{
    method_id: i32,
    service: Arc<P2pCallService<S, C>>,
    certificate_authority: Option<Arc<dyn P2pCallCertificateAuthority>>,
}

impl<S, C> P2pCallMethodHandler<S, C>
where
    S: P2pMailboxStore,
    C: P2pCallStateStore,
{
    pub fn new(method_id: i32, service: Arc<P2pCallService<S, C>>) -> Self {
        Self {
            method_id,
            service,
            certificate_authority: None,
        }
    }

    /// Checks the sender and every recipient before making any delivery side effect.
    fn authorize_devices(
        &self,
        context: &RpcContext,
        app_id: i64,
        sender: (i64, i64),
        targets: impl IntoIterator<Item = (i64, i64)>,
    ) -> ProtocolResult<()> {
        let Some(authority) = &self.certificate_authority else {
            return if context.tenant_id().is_some() {
                Err(peer_certificate::unavailable("call certificate authority"))
            } else {
                Ok(())
            };
        };
        let mut seen = std::collections::HashSet::from([sender]);
        let targets: Vec<_> = targets
            .into_iter()
            .filter(|target| seen.insert(*target))
            .collect();
        block_on_call_protocol(async {
            authority
                .authorize_device(context, app_id, sender.0, sender.1)
                .await?;
            for (account, device) in targets {
                authority
                    .authorize_device(context, app_id, account, device)
                    .await?;
            }
            Ok(())
        })
    }

    /// Authorizes the exact sender and recipient of an encrypted signal.
    fn authorize_signal(
        &self,
        context: &RpcContext,
        app_id: i64,
        signal: &P2pCallSignal,
    ) -> ProtocolResult<()> {
        self.authorize_devices(
            context,
            app_id,
            (signal.sender_account_id, signal.sender_device_id),
            [(signal.target_account_id, signal.target_device_id)],
        )
    }

    fn handle_get_ice_servers(
        &self,
        context: &RpcContext,
        params: &[u8],
    ) -> ProtocolResult<Vec<u8>> {
        let request = decode_request::<P2pCallGetIceServersRequest>(params)?;
        let app_id = context_app_id(context, request.app_id)?;
        authorize_account(context, request.account_id)?;
        let issued = block_on_call(self.service.get_ice_servers(
            app_id,
            request.account_id,
            now_ms(),
        ))?;
        Ok(P2pCallGetIceServersResponse {
            stun_urls: issued.stun_urls,
            turn_urls: issued.turn_urls,
            turn_username: issued.turn_username,
            turn_credential: issued.turn_credential,
            expires_at: issued.expires_at,
        }
        .encode_to_vec())
    }

    fn handle_send_signal(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = decode_request::<P2pCallSendSignalRequest>(params)?;
        let signal = request.signal.ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "signal is required".to_string(),
        })?;
        let app_id = context_app_id(context, signal.app_id)?;
        authorize_sender_device(context, signal.sender_account_id, signal.sender_device_id)?;
        let received_at = now_ms();
        self.authorize_signal(context, app_id, &signal)?;
        let ack = block_on_call(self.service.send_signal(signal, app_id, received_at))?;
        debug!(
            app_id = ack.app_id,
            sender_account_id = ack.sender_account_id,
            sender_device_id = ack.sender_device_id,
            target_account_id = ack.target_account_id,
            target_device_id = ack.target_device_id,
            request_id = context.request_id(),
            route = ack.route,
            "p2p call signal delivered"
        );
        Ok(P2pCallSendSignalResponse {
            success: true,
            ack: Some(ack),
        }
        .encode_to_vec())
    }

    fn handle_request_call(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = decode_request::<P2pCallRequestRequest>(params)?;
        let app_id = context_app_id(context, request.app_id)?;
        authorize_sender_device(context, request.caller_account_id, request.caller_device_id)?;
        let received_at = now_ms();
        let targets = request
            .targets
            .iter()
            .map(target_identity)
            .collect::<Result<Vec<_>, _>>()
            .map_err(map_call_error)?;
        self.authorize_devices(
            context,
            app_id,
            (request.caller_account_id, request.caller_device_id),
            targets,
        )?;
        let (record, delivery_acks) = block_on_call(self.service.request_call(
            request.call_id,
            app_id,
            request.caller_account_id,
            request.caller_device_id,
            request.targets,
            request.encrypted_offer,
            received_at,
        ))?;
        debug!(
            app_id = record.app_id,
            caller_account_id = record.caller_account_id,
            caller_device_id = record.caller_device_id,
            target_count = record.targets.len(),
            request_id = context.request_id(),
            "p2p call requested"
        );
        Ok(P2pCallRequestResponse {
            success: true,
            call_id: record.call_id,
            delivery_acks,
        }
        .encode_to_vec())
    }

    fn handle_accept(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = decode_request::<P2pCallAcceptRequest>(params)?;
        let signal = request
            .answer_signal
            .ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "answer_signal is required".to_string(),
            })?;
        let app_id = context_app_id(context, signal.app_id)?;
        authorize_sender_device(context, signal.sender_account_id, signal.sender_device_id)?;
        let received_at = now_ms();
        self.authorize_signal(context, app_id, &signal)?;
        block_on_call(
            self.service
                .accept_call(&request.call_id, signal, app_id, received_at),
        )?;
        Ok(P2pCallAcceptResponse { success: true }.encode_to_vec())
    }

    fn handle_reject(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = decode_request::<P2pCallRejectRequest>(params)?;
        let app_id = context_app_id(context, request.app_id)?;
        self.finish_call(
            context,
            app_id,
            &request.call_id,
            (request.account_id, request.device_id),
            CallTermination::Rejected,
        )?;
        Ok(P2pCallRejectResponse { success: true }.encode_to_vec())
    }

    fn handle_hangup(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = decode_request::<P2pCallHangupRequest>(params)?;
        let app_id = context_app_id(context, request.app_id)?;
        self.finish_call(
            context,
            app_id,
            &request.call_id,
            (request.account_id, request.device_id),
            CallTermination::Ended,
        )?;
        Ok(P2pCallHangupResponse { success: true }.encode_to_vec())
    }

    /// Authorizes the participants in a terminal transition before committing or notifying anyone.
    fn finish_call(
        &self,
        context: &RpcContext,
        app_id: i64,
        call_id: &str,
        sender: (i64, i64),
        termination: CallTermination,
    ) -> ProtocolResult<()> {
        let received_at = now_ms();
        authorize_sender_device(context, sender.0, sender.1)?;
        let record = block_on_call(self.service.require_participant(
            app_id,
            call_id,
            sender.0,
            Some(sender.1),
        ))?;
        let targets = call_counterpart_devices(&record, sender).map_err(map_call_error)?;
        self.authorize_devices(context, app_id, sender, targets)?;
        block_on_call(
            self.service
                .finish_call(record, sender, termination, received_at),
        )
    }

    fn handle_get_state(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        let request = decode_request::<P2pCallGetStateRequest>(params)?;
        let app_id = context_app_id(context, request.app_id)?;
        authorize_account(context, request.account_id)?;
        let record = block_on_call(self.service.get_state(
            &request.call_id,
            app_id,
            request.account_id,
        ))?;
        Ok(P2pCallGetStateResponse {
            call_id: record.call_id,
            state: record.state,
            targets: record.targets,
        }
        .encode_to_vec())
    }
}

impl<S, C> RpcHandler for P2pCallMethodHandler<S, C>
where
    S: P2pMailboxStore,
    C: P2pCallStateStore,
{
    fn handle(&self, context: &RpcContext, params: &[u8]) -> ProtocolResult<Vec<u8>> {
        match self.method_id {
            x if x == ApiMethodId::ApiP2pCallrequest as i32 => {
                self.handle_request_call(context, params)
            }
            x if x == ApiMethodId::ApiP2pCallaccept as i32 => self.handle_accept(context, params),
            x if x == ApiMethodId::ApiP2pCallreject as i32 => self.handle_reject(context, params),
            x if x == ApiMethodId::ApiP2pCallhangup as i32 => self.handle_hangup(context, params),
            x if x == ApiMethodId::ApiP2pCallgeticeservers as i32 => {
                self.handle_get_ice_servers(context, params)
            }
            x if x == ApiMethodId::ApiP2pCallgetstate as i32 => {
                self.handle_get_state(context, params)
            }
            x if x == ApiMethodId::ApiP2pCallsendsignal as i32 => {
                self.handle_send_signal(context, params)
            }
            other => Err(ProtocolError::InvalidConstructorId(other)),
        }
    }

    fn method_id(&self) -> i32 {
        self.method_id
    }

    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }
}

/// Register P2P call handlers into the gateway registry.
pub fn register_p2p_call_handlers<S, C>(
    registry: &mut MethodRegistry,
    service: Arc<P2pCallService<S, C>>,
) where
    S: P2pMailboxStore,
    C: P2pCallStateStore,
{
    register_p2p_call_handlers_with_authority(registry, service, None);
}

/// Registers call RPCs with the live device certificate authority.
pub fn register_p2p_call_handlers_with_authority<S, C>(
    registry: &mut MethodRegistry,
    service: Arc<P2pCallService<S, C>>,
    certificate_authority: Option<Arc<dyn P2pCallCertificateAuthority>>,
) where
    S: P2pMailboxStore,
    C: P2pCallStateStore,
{
    let methods = [
        (
            ApiMethodId::ApiP2pCallrequest as i32,
            "p2p.callRequest",
            true,
        ),
        (ApiMethodId::ApiP2pCallaccept as i32, "p2p.callAccept", true),
        (ApiMethodId::ApiP2pCallreject as i32, "p2p.callReject", true),
        (ApiMethodId::ApiP2pCallhangup as i32, "p2p.callHangup", true),
        (
            ApiMethodId::ApiP2pCallsendsignal as i32,
            "p2p.callSendSignal",
            true,
        ),
        (
            ApiMethodId::ApiP2pCallgetstate as i32,
            "p2p.callGetState",
            false,
        ),
        (
            ApiMethodId::ApiP2pCallgeticeservers as i32,
            "p2p.callGetIceServers",
            false,
        ),
    ];

    for (method_id, name, mutating) in methods {
        registry.register(
            MethodMeta {
                method_id,
                name: name.to_string(),
                mutating,
                requires_auth: true,
                revoke_time_limit: None,
            },
            Box::new(P2pCallMethodHandler {
                method_id,
                service: Arc::clone(&service),
                certificate_authority: certificate_authority.clone(),
            }),
        );
    }
}
