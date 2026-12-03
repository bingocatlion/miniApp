//! Server-side wire2 session authentication (wire2-spec §11, §14): one orchestrator shared by every server role
//! (`MessageServer::handle_connection`, the backend WebSocket actor).
//!
//! ```text
//! HS_FINISH ── ClientAuth{resume_token?, access_token?} ──▶ Wire2SessionAuth::on_established
//!   resume_token valid  ─▶ SESSION(RESUMED, new token) + replayed PUSHes        (identity re-validated)
//!   resume_token invalid ─▶ SESSION(RESUME_REJECTED) then the access_token path
//!   access_token valid  ─▶ SESSION(AUTHENTICATED, token)  (device binding checked first)
//!   otherwise           ─▶ SESSION(PENDING_AUTH[, reason])  → only the wire allowlist is callable
//! PENDING_AUTH ── REQUEST wire.Authenticate ──▶ on_authenticate_request ─▶ RESPONSE + SESSION(AUTHENTICATED)
//! connection closed ─▶ detach (starts the resume token TTL with the session's push state)
//! ```
//!
//! Credential verification is delegated to a [`SessionAuthenticator`] (the backend verifies its JWT and the
//! revocable session); the orchestrator enforces the protocol rules on top: the verified device id must equal the
//! id derived from the Noise static key, a channel never switches accounts, resume tokens are single use and bound
//! to the device key and app. All frames it returns are already sealed, in send order (callers hold the
//! connection's send lock while enqueueing them).

use crate::wire2::auth::{
    authenticate_error_message, authenticate_response_message, check_device_binding, device_ref,
    pending_auth_message, session_message,
};
use crate::wire2::control::{
    error_code, session_state, AuthenticateRequest, AuthenticateResponse, ClientAuth, SessionState,
    Status, MESSAGE_ENVELOPE_V2,
};
use crate::wire2::resume::{token_key, Redeemed, ResumeGate, ResumeRejection, ResumeStore};
use crate::wire2::{SessionHandle, WireResult};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// Platform proof and the additional device session required by a user access token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformChannelBinding {
    /// Digest of the registered Noise static public key.
    pub noise_key_hash: [u8; 32],
    /// Device session reference when the primary authorization is an OAuth access token.
    pub device_auth_session_id: Option<uuid::Uuid>,
}

/// Identity proven by a verified credential (the Uk dispatch layer keeps numeric ids).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AuthenticatedIdentity {
    /// Protocol user id (account).
    pub user_id: i64,
    /// Device id named by the credential.
    pub device_id: i64,
    /// Proof and session binding for a platform-issued device ID.
    pub platform_binding: Option<PlatformChannelBinding>,
    /// Uk session id.
    pub session_id: i64,
    /// App id the credential is scoped to.
    pub app_id: i64,
    /// Revocable authorization session id (opaque).
    pub auth_session_id: String,
    /// Tenant id (opaque).
    pub tenant_id: String,
    /// Account ref reported in SESSION bodies.
    pub account_ref: String,
    /// Credential expiry (UTC µs, 0 = unknown).
    pub session_expires_at_us: i64,
}

/// Boxed future returned by [`SessionAuthenticator`] methods.
pub type AuthFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, Status>> + Send + 'a>>;

/// Verifies the exact Noise key for platform identities and the derived ID for legacy credentials.
fn verify_identity_device(
    identity: &AuthenticatedIdentity,
    client_static: &[u8; 32],
) -> Result<(), Status> {
    match identity.platform_binding {
        None => check_device_binding(identity.device_id, client_static),
        Some(binding)
            if identity.device_id > 0
                && binding.noise_key_hash
                    == crate::wire2::endpoint::static_key_hash(client_static) =>
        {
            Ok(())
        }
        Some(_) => Err(Status {
            code: error_code::PERMISSION_DENIED,
            safe_message: crate::wire2::auth::DEVICE_KEY_MISMATCH.to_owned(),
            ..Default::default()
        }),
    }
}

/// Maps transport resume rejection to its existing stable authentication status.
fn resume_rejected(reason: ResumeRejection) -> Status {
    Status {
        code: error_code::AUTH_REQUIRED,
        safe_message: reason.safe_message().to_string(),
        ..Default::default()
    }
}

/// Credential verifier plugged into [`Wire2SessionAuth`].
pub trait SessionAuthenticator: Send + Sync {
    /// Verify an access token (signature, expiry, revocation) and return the identity it names. Errors carry a
    /// safe `Status` (never internal causes).
    fn verify_access_token<'a>(
        &'a self,
        access_token: &'a str,
    ) -> AuthFuture<'a, AuthenticatedIdentity>;

    /// Checks whether an authenticated identity may use the application named by a Noise channel.
    fn verify_application_binding(
        &self,
        _app_ref: &str,
        _identity: &AuthenticatedIdentity,
        _envelope_v2: bool,
    ) -> Result<(), Status> {
        Ok(())
    }

    /// Re-check that a resumed identity's authorization session is still active (default: accept).
    fn revalidate<'a>(&'a self, identity: &'a AuthenticatedIdentity) -> AuthFuture<'a, ()> {
        let _ = identity;
        Box::pin(async { Ok(()) })
    }

    /// Checks an authorization rotation for an otherwise identical authenticated principal.
    fn verify_platform_rotation<'a>(
        &'a self,
        _bound: &'a AuthenticatedIdentity,
        _candidate: &'a AuthenticatedIdentity,
    ) -> AuthFuture<'a, ()> {
        Box::pin(async { Err(account_switch_forbidden()) })
    }
}

/// The current Noise channel is never used to change accounts.
fn account_switch_forbidden() -> Status {
    Status {
        code: error_code::PERMISSION_DENIED,
        safe_message: "ACCOUNT_SWITCH_FORBIDDEN".into(),
        ..Default::default()
    }
}

/// Detached v2 connection state that can be resumed on another node.
pub struct SharedResumeEntry {
    /// SHA-256 digest of the resume token.
    pub token_hash: [u8; 32],
    /// Authorization to revalidate before rebinding.
    pub identity: AuthenticatedIdentity,
    /// App reference verified by the Noise transcript.
    pub app_ref: String,
    /// Digest of the device's Noise public key.
    pub static_key_hash: [u8; 32],
    /// Sequenced and buffered pushes from the closed link.
    pub push: crate::wire2::PushResumeState,
    /// Detached connection role and live push permission.
    pub gate: ResumeGate,
    /// Maximum time available for recovery after detachment.
    pub ttl_ms: u32,
}

/// Result of atomically redeeming a matching shared token.
pub enum SharedResumeTake {
    /// One matching session was removed before returning its state.
    Found(Redeemed<AuthenticatedIdentity>),
    /// The token expired and its record was removed.
    Expired,
    /// No session matches this token and channel binding.
    Missing,
}

/// Single-use storage of detached v2 sessions across protocol nodes.
pub trait SharedResumeStore: Send + Sync {
    /// Stores the entry for its remaining life.
    fn save(&self, entry: SharedResumeEntry) -> AuthFuture<'_, ()>;

    /// Removes exactly one matching entry, scoped by channel binding.
    fn take<'a>(
        &'a self,
        token_hash: [u8; 32],
        app_ref: &'a str,
        static_key_hash: [u8; 32],
    ) -> AuthFuture<'a, SharedResumeTake>;
}

/// Result of one authentication step.
#[derive(Debug, Default)]
pub struct AuthStep {
    /// Sealed frames to send now, in order (SESSION / RESPONSE / ERROR, then replayed PUSHes).
    pub frames: Vec<Vec<u8>>,
    /// The identity the channel is bound to after this step (`None` = still PENDING_AUTH).
    pub identity: Option<AuthenticatedIdentity>,
    /// Whether the channel was resumed (pushes replayed).
    pub resumed: bool,
    /// The verified v2 gate to restore on this new connection after resume.
    pub resume_gate: Option<ResumeGate>,
    /// Why a presented credential was not accepted (logged by the adapter; already reported to the client).
    pub rejection: Option<Status>,
}

/// Connection facts the orchestrator binds credentials and resume tokens to.
#[derive(Debug, Clone, Copy)]
pub struct ChannelFacts<'a> {
    /// Connection id (resume token owner).
    pub connection_id: &'a str,
    /// Device Noise static public key proven in msg3.
    pub client_static: &'a [u8; 32],
    /// Prologue app_ref.
    pub app_ref: &'a str,
}

/// The shared orchestrator.
pub struct Wire2SessionAuth {
    authenticator: Arc<dyn SessionAuthenticator>,
    resume: Arc<ResumeStore<AuthenticatedIdentity>>,
    shared_resume: Option<Arc<dyn SharedResumeStore>>,
}

impl std::fmt::Debug for Wire2SessionAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wire2SessionAuth")
            .field("resume_entries", &self.resume.len())
            .finish_non_exhaustive()
    }
}

impl Wire2SessionAuth {
    /// Orchestrator over `authenticator` with its own resume store.
    pub fn new(authenticator: Arc<dyn SessionAuthenticator>) -> Self {
        Self::with_resume_store(authenticator, Arc::new(ResumeStore::default()))
    }

    /// Orchestrator sharing a resume store (one store per Edge node).
    pub fn with_resume_store(
        authenticator: Arc<dyn SessionAuthenticator>,
        resume: Arc<ResumeStore<AuthenticatedIdentity>>,
    ) -> Self {
        Self {
            authenticator,
            resume,
            shared_resume: None,
        }
    }

    /// Makes detached v2 sessions redeemable by other nodes of this service.
    pub fn with_shared_resume(mut self, store: Arc<dyn SharedResumeStore>) -> Self {
        self.shared_resume = Some(store);
        self
    }

    /// Resume store (tests, metrics).
    pub fn resume_store(&self) -> &Arc<ResumeStore<AuthenticatedIdentity>> {
        &self.resume
    }

    /// Process the msg3 `ClientAuth` right after the handshake. Always produces exactly one terminal SESSION
    /// (AUTHENTICATED, RESUMED or PENDING_AUTH), possibly preceded by SESSION(RESUME_REJECTED).
    pub async fn on_established(
        &self,
        facts: ChannelFacts<'_>,
        auth: &ClientAuth,
        session: &SessionHandle,
    ) -> WireResult<AuthStep> {
        // frames are sealed in send (= nonce) order as decisions are taken
        let mut frames = Vec::new();
        if !auth.resume_token.is_empty() {
            let resumed = match self.try_resume(facts, auth, session).await {
                Ok(redeemed) => match redeemed.push.replay_from(auth.last_acked_push_seq) {
                    Some(replay_from) => Ok((redeemed, replay_from)),
                    None => Err(resume_rejected(ResumeRejection::Unknown)),
                },
                Err(reason) => Err(reason),
            };
            match resumed {
                Ok((
                    Redeemed {
                        identity,
                        push,
                        gate,
                    },
                    replay_from,
                )) => {
                    // SESSION(RESUMED) precedes the replayed PUSHes on the wire (sealing order = nonce order)
                    let body = self.authenticated_body(facts, &identity, replay_from);
                    frames.extend(session.seal(&session_message(session_state::RESUMED, &body))?);
                    let (_, replay) = session
                        .session
                        .lock()
                        .resume_pushes(push, auth.last_acked_push_seq)?;
                    frames.extend(replay);
                    session.set_authenticated(true);
                    tracing::info!(
                        connection_id = facts.connection_id,
                        device_id = identity.device_id,
                        replay_from,
                        "wire2 session resumed"
                    );
                    return Ok(AuthStep {
                        frames,
                        identity: Some(identity),
                        resumed: true,
                        resume_gate: gate,
                        rejection: None,
                    });
                }
                Err(status) => {
                    tracing::info!(
                        connection_id = facts.connection_id,
                        reason = %status.safe_message,
                        "resume token rejected"
                    );
                    frames.extend(session.seal(&session_message(
                        session_state::RESUME_REJECTED,
                        &SessionState {
                            reason: Some(status),
                            ..Default::default()
                        },
                    ))?);
                }
            }
        }
        let mut rejection = None;
        if !auth.access_token.is_empty() {
            match self.verify(facts, &auth.access_token, session).await {
                Ok(identity) => {
                    let mut step = self.authenticated(facts, identity, session, Vec::new())?;
                    frames.extend(step.frames);
                    step.frames = frames;
                    return Ok(step);
                }
                Err(status) => rejection = Some(status),
            }
        }
        let pending = pending_auth_message(
            &device_ref(crate::wire2::device_id_for_static_key(facts.client_static)),
            rejection.clone(),
        );
        frames.extend(session.seal(&pending)?);
        Ok(AuthStep {
            frames,
            identity: None,
            resumed: false,
            resume_gate: None,
            rejection,
        })
    }

    async fn try_resume(
        &self,
        facts: ChannelFacts<'_>,
        auth: &ClientAuth,
        session: &SessionHandle,
    ) -> Result<Redeemed<AuthenticatedIdentity>, Status> {
        let redeemed = match self.resume.redeem(
            &auth.resume_token,
            facts.app_ref,
            facts.client_static,
            crate::time::Instant::now(),
        ) {
            Ok(redeemed) => redeemed,
            Err(ResumeRejection::Unknown) => self.redeem_shared(facts, &auth.resume_token).await?,
            Err(reason) => return Err(resume_rejected(reason)),
        };
        if verify_identity_device(&redeemed.identity, facts.client_static).is_err() {
            return Err(resume_rejected(ResumeRejection::BindingMismatch));
        }
        if redeemed.gate.is_some() != session.has_capability(MESSAGE_ENVELOPE_V2) {
            return Err(resume_rejected(ResumeRejection::BindingMismatch));
        }
        self.verify_application_binding(facts, &redeemed.identity, session)
            .map_err(|_| resume_rejected(ResumeRejection::BindingMismatch))?;
        if matches!(
            redeemed.gate,
            Some(ResumeGate::Pending | ResumeGate::FileTransferOnly)
        ) && (!redeemed.push.unacked.is_empty() || !redeemed.push.buffered.is_empty())
        {
            return Err(resume_rejected(ResumeRejection::BindingMismatch));
        }
        if let Err(status) = self.authenticator.revalidate(&redeemed.identity).await {
            tracing::info!(connection_id = facts.connection_id, reason = %status.safe_message, "resumed identity no longer valid");
            return Err(if status.code == error_code::UNAVAILABLE {
                status
            } else {
                resume_rejected(ResumeRejection::Unknown)
            });
        }
        Ok(redeemed)
    }

    /// Claims a remotely detached token through the exact channel binding.
    async fn redeem_shared(
        &self,
        facts: ChannelFacts<'_>,
        token: &[u8],
    ) -> Result<Redeemed<AuthenticatedIdentity>, Status> {
        let Some(store) = &self.shared_resume else {
            return Err(resume_rejected(ResumeRejection::Unknown));
        };
        match store
            .take(
                token_key(token),
                facts.app_ref,
                crate::wire2::endpoint::static_key_hash(facts.client_static),
            )
            .await
        {
            Ok(SharedResumeTake::Found(entry)) => Ok(entry),
            Ok(SharedResumeTake::Expired) => Err(resume_rejected(ResumeRejection::Expired)),
            Ok(SharedResumeTake::Missing) => Err(resume_rejected(ResumeRejection::Unknown)),
            Err(status) => {
                tracing::warn!(connection_id = facts.connection_id, reason = %status.safe_message, "shared resume lookup failed");
                Err(status)
            }
        }
    }

    /// Verifies the credential and binds it to this Noise device and application.
    async fn verify(
        &self,
        facts: ChannelFacts<'_>,
        token: &str,
        session: &SessionHandle,
    ) -> Result<AuthenticatedIdentity, Status> {
        let identity = self.authenticator.verify_access_token(token).await.inspect_err(|status| {
            tracing::info!(connection_id = facts.connection_id, reason = %status.safe_message, "access token rejected");
        })?;
        verify_identity_device(&identity, facts.client_static)?;
        self.verify_application_binding(facts, &identity, session)?;
        Ok(identity)
    }

    /// Applies the gateway binding before any SESSION or resume replay is published.
    fn verify_application_binding(
        &self,
        facts: ChannelFacts<'_>,
        identity: &AuthenticatedIdentity,
        session: &SessionHandle,
    ) -> Result<(), Status> {
        self.authenticator.verify_application_binding(
            facts.app_ref,
            identity,
            session.has_capability(MESSAGE_ENVELOPE_V2),
        )
    }

    fn authenticated_body(
        &self,
        facts: ChannelFacts<'_>,
        identity: &AuthenticatedIdentity,
        replay_from: u64,
    ) -> SessionState {
        let token = self.resume.issue(
            facts.connection_id,
            identity.clone(),
            facts.app_ref,
            facts.client_static,
        );
        SessionState {
            account_ref: identity.account_ref.clone(),
            device_ref: device_ref(identity.device_id),
            resume_token: token.to_vec(),
            resume_ttl_ms: self.resume.ttl_ms(),
            session_expires_at_us: identity.session_expires_at_us,
            replay_from_push_seq: replay_from,
            reason: None,
        }
    }

    fn authenticated(
        &self,
        facts: ChannelFacts<'_>,
        identity: AuthenticatedIdentity,
        session: &SessionHandle,
        mut messages: Vec<crate::wire2::WireMessage>,
    ) -> WireResult<AuthStep> {
        messages.push(session_message(
            session_state::AUTHENTICATED,
            &self.authenticated_body(facts, &identity, 0),
        ));
        session.set_authenticated(true);
        tracing::info!(
            connection_id = facts.connection_id,
            device_id = identity.device_id,
            app_id = identity.app_id,
            "wire2 channel authenticated"
        );
        Ok(AuthStep {
            frames: seal_all(session, &messages)?,
            identity: Some(identity),
            resumed: false,
            resume_gate: None,
            rejection: None,
        })
    }

    /// Handle a `wire.Authenticate` REQUEST (`current` = identity already bound to the channel, if any).
    pub async fn on_authenticate_request(
        &self,
        facts: ChannelFacts<'_>,
        wire_request_id: u64,
        request: &AuthenticateRequest,
        current: Option<&AuthenticatedIdentity>,
        session: &SessionHandle,
    ) -> WireResult<AuthStep> {
        let identity = match self.verify(facts, &request.access_token, session).await {
            Ok(identity) => identity,
            Err(status) => {
                let frames = session.seal(&authenticate_error_message(wire_request_id, &status))?;
                return Ok(AuthStep {
                    frames,
                    identity: current.cloned(),
                    resumed: false,
                    resume_gate: None,
                    rejection: Some(status),
                });
            }
        };
        if let Some(bound) = current {
            let changes_principal = bound.user_id != identity.user_id
                || bound.app_id != identity.app_id
                || bound.tenant_id != identity.tenant_id
                || bound.device_id != identity.device_id;
            let changes_authority = bound.platform_binding != identity.platform_binding
                || (bound.platform_binding.is_some()
                    && bound.auth_session_id != identity.auth_session_id);
            let refusal = if changes_principal {
                Some(account_switch_forbidden())
            } else if changes_authority {
                self.authenticator
                    .verify_platform_rotation(bound, &identity)
                    .await
                    .err()
            } else {
                None
            };
            if let Some(status) = refusal {
                let frames = session.seal(&authenticate_error_message(wire_request_id, &status))?;
                return Ok(AuthStep {
                    frames,
                    identity: Some(bound.clone()),
                    resumed: false,
                    resume_gate: None,
                    rejection: Some(status),
                });
            }
        }
        let response = AuthenticateResponse {
            account_ref: identity.account_ref.clone(),
            session_expires_at_us: identity.session_expires_at_us,
        };
        self.authenticated(
            facts,
            identity,
            session,
            vec![authenticate_response_message(wire_request_id, &response)],
        )
    }

    /// The connection closed: keep its push state behind its resume token for the TTL.
    pub fn detach(&self, connection_id: &str, session: &SessionHandle) -> bool {
        self.detach_with_gate(connection_id, session, ResumeGate::Pending)
    }

    /// Removes the attached token without persisting resume state for the revoked socket.
    pub fn discard_resume_attachment(&self, connection_id: &str) {
        self.resume.take_attachment(connection_id);
    }

    /// Detaches a bound connection with the role and live-delivery state saved at close.
    pub fn detach_with_gate(
        &self,
        connection_id: &str,
        session: &SessionHandle,
        gate: ResumeGate,
    ) -> bool {
        let push = session.session.lock().push_resume_state();
        let gate = session.has_capability(MESSAGE_ENVELOPE_V2).then_some(gate);
        let detached =
            self.resume
                .detach_with_gate(connection_id, push, gate, crate::time::Instant::now());
        self.resume.purge_expired(crate::time::Instant::now());
        detached
    }

    /// Persists a real socket's state in the selected resume store.
    pub async fn detach_connection(
        &self,
        connection_id: &str,
        session: &SessionHandle,
        gate: ResumeGate,
    ) -> bool {
        let Some(store) = self
            .shared_resume
            .as_ref()
            .filter(|_| session.has_capability(MESSAGE_ENVELOPE_V2))
        else {
            return self.detach_with_gate(connection_id, session, gate);
        };
        self.resume.purge_expired(crate::time::Instant::now());
        let Some(attachment) = self.resume.take_attachment(connection_id) else {
            return false;
        };
        let push = session.session.lock().push_resume_state();
        let entry = SharedResumeEntry {
            token_hash: attachment.token_hash,
            identity: attachment.identity,
            app_ref: attachment.app_ref,
            static_key_hash: attachment.static_key_hash,
            push,
            gate,
            ttl_ms: self.resume.ttl_ms(),
        };
        // A failed acknowledgement may follow a successful commit. Never retain a second redeemable copy.
        if let Err(status) = store.save(entry).await {
            tracing::warn!(connection_id, reason = %status.safe_message, "shared resume save failed");
            return false;
        }
        true
    }
}

fn seal_all(
    session: &SessionHandle,
    messages: &[crate::wire2::WireMessage],
) -> WireResult<Vec<Vec<u8>>> {
    let mut frames = Vec::new();
    for m in messages {
        frames.extend(session.seal(m)?);
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire2::auth::{
        credentials_rejected, decode_session_state, DEVICE_KEY_MISMATCH,
        WIRE_AUTHENTICATE_METHOD_ID,
    };
    use crate::wire2::control::ClientOffer;
    use crate::wire2::keys::{x25519_public, PinnedServerKey, ServerKeySet};
    use crate::wire2::noise::RekeyPolicy;
    use crate::wire2::session::DefaultAcceptPolicy;
    use crate::wire2::{
        device_id_for_static_key, ClientEndpoint, ClientEvent, ClientHandshakeConfig, Fields,
        ServerEndpoint, ServerEvent, TransportKind, WireMessage,
    };
    use prost::Message as _;
    use std::sync::atomic::{AtomicBool, Ordering};

    const SERVER: [u8; 32] = [0x61; 32];
    const CLIENT: [u8; 32] = [0x62; 32];
    const OTHER_CLIENT: [u8; 32] = [0x63; 32];
    const NOW: i64 = 1_800_000_000_000_000;

    /// TEST-ONLY authenticator: `tok:<user>:<device>` tokens; `revoked` user ids fail revalidation.
    struct FakeTokens {
        revoked: Vec<i64>,
        allow_application: Option<Arc<AtomicBool>>,
    }

    impl SessionAuthenticator for FakeTokens {
        fn verify_access_token<'a>(
            &'a self,
            access_token: &'a str,
        ) -> AuthFuture<'a, AuthenticatedIdentity> {
            Box::pin(async move {
                let parts: Vec<&str> = access_token.split(':').collect();
                match parts.as_slice() {
                    ["tok", user, device] => Ok(AuthenticatedIdentity {
                        user_id: user.parse().unwrap(),
                        device_id: device.parse().unwrap(),
                        platform_binding: None,
                        session_id: 7,
                        app_id: 1,
                        auth_session_id: "as-1".into(),
                        tenant_id: "t-1".into(),
                        account_ref: format!("acct_{user}"),
                        session_expires_at_us: NOW + 1,
                    }),
                    _ => Err(credentials_rejected()),
                }
            })
        }

        fn revalidate<'a>(&'a self, identity: &'a AuthenticatedIdentity) -> AuthFuture<'a, ()> {
            let revoked = self.revoked.contains(&identity.user_id);
            Box::pin(async move {
                if revoked {
                    Err(credentials_rejected())
                } else {
                    Ok(())
                }
            })
        }

        /// Allows this fixture to simulate a host being rebound while a device is detached.
        fn verify_application_binding(
            &self,
            _app_ref: &str,
            _identity: &AuthenticatedIdentity,
            envelope_v2: bool,
        ) -> Result<(), Status> {
            if envelope_v2
                && self
                    .allow_application
                    .as_ref()
                    .is_some_and(|allowed| !allowed.load(Ordering::SeqCst))
            {
                return Err(credentials_rejected());
            }
            Ok(())
        }
    }

    fn orchestrator(revoked: Vec<i64>) -> Wire2SessionAuth {
        Wire2SessionAuth::new(Arc::new(FakeTokens {
            revoked,
            allow_application: None,
        }))
    }

    fn token_for(user: i64, key: &[u8; 32]) -> String {
        format!(
            "tok:{user}:{}",
            device_id_for_static_key(&x25519_public(key))
        )
    }

    /// Handshake with `auth` in msg3; returns the client endpoint, server session and the msg3 auth.
    fn connect(
        client_key: [u8; 32],
        auth: ClientAuth,
    ) -> (ClientEndpoint, SessionHandle, ClientAuth, [u8; 32]) {
        connect_with_capabilities(client_key, auth, Vec::new())
    }

    /// Connects using a client and server that both support the requested capabilities.
    fn connect_with_capabilities(
        client_key: [u8; 32],
        auth: ClientAuth,
        capabilities: Vec<String>,
    ) -> (ClientEndpoint, SessionHandle, ClientAuth, [u8; 32]) {
        let cfg = ClientHandshakeConfig {
            server_key: PinnedServerKey::from_public(x25519_public(&SERVER)),
            app_ref: "app_auth_test".into(),
            client_build: "session-auth-tests".into(),
            transport: TransportKind::Wss,
            client_static_private: client_key,
            offer: ClientOffer {
                capabilities: capabilities.clone(),
                ..ClientOffer::default()
            },
            rekey: RekeyPolicy::default(),
        };
        let (mut c, init) = ClientEndpoint::connect(cfg, auth).unwrap();
        let keys = Arc::new(ServerKeySet::single_active(SERVER, NOW - 1));
        let mut s = ServerEndpoint::new(
            keys,
            Arc::new(DefaultAcceptPolicy {
                capabilities,
                ..DefaultAcceptPolicy::default()
            }),
            TransportKind::Wss,
            RekeyPolicy::default(),
        );
        let (_, resp) = s.on_frame(&init, NOW).unwrap();
        let (_, fin) = c.on_frame(&resp[0]).unwrap();
        match s.on_frame(&fin[0], NOW).unwrap().0 {
            ServerEvent::Established {
                auth,
                session,
                client_static,
                ..
            } => (c, session, auth, client_static),
            other => panic!("{other:?}"),
        }
    }

    fn facts<'a>(connection_id: &'a str, client_static: &'a [u8; 32]) -> ChannelFacts<'a> {
        ChannelFacts {
            connection_id,
            client_static,
            app_ref: "app_auth_test",
        }
    }

    fn open_all(c: &mut ClientEndpoint, frames: &[Vec<u8>]) -> Vec<WireMessage> {
        let mut out = Vec::new();
        for f in frames {
            if let (ClientEvent::Messages(m), _) = c.on_frame(f).unwrap() {
                out.extend(m);
            }
        }
        out
    }

    fn sessions(messages: &[WireMessage]) -> Vec<(u8, SessionState)> {
        messages.iter().filter_map(decode_session_state).collect()
    }

    #[tokio::test]
    async fn valid_access_token_in_msg3_authenticates_and_issues_a_resume_token() {
        let o = orchestrator(vec![]);
        let token = token_for(42, &CLIENT);
        let (mut c, session, auth, key) = connect(
            CLIENT,
            ClientAuth {
                access_token: token,
                ..Default::default()
            },
        );
        let step = o
            .on_established(facts("c1", &key), &auth, &session)
            .await
            .unwrap();
        let identity = step.identity.clone().expect("authenticated");
        assert_eq!(
            (identity.user_id, identity.device_id),
            (42, device_id_for_static_key(&key))
        );
        assert!(
            session.session.lock().is_authenticated(),
            "the wire allowlist no longer applies"
        );
        let got = sessions(&open_all(&mut c, &step.frames));
        assert_eq!(got.len(), 1);
        let (state, body) = &got[0];
        assert_eq!(*state, session_state::AUTHENTICATED);
        assert_eq!(body.account_ref, "acct_42");
        assert_eq!(body.device_ref, device_ref(identity.device_id));
        assert_eq!(body.resume_token.len(), 32);
        assert_eq!(body.resume_ttl_ms, 300_000);
        assert_eq!(o.resume_store().len(), 1);
        assert!(!step.resumed && step.rejection.is_none());
    }

    #[tokio::test]
    async fn a_token_for_another_device_never_authenticates() {
        let o = orchestrator(vec![]);
        let stolen = token_for(42, &OTHER_CLIENT);
        let (mut c, session, auth, key) = connect(
            CLIENT,
            ClientAuth {
                access_token: stolen,
                ..Default::default()
            },
        );
        let step = o
            .on_established(facts("c1", &key), &auth, &session)
            .await
            .unwrap();
        assert!(step.identity.is_none());
        assert!(!session.session.lock().is_authenticated());
        assert_eq!(
            step.rejection.as_ref().map(|s| s.safe_message.as_str()),
            Some(DEVICE_KEY_MISMATCH)
        );
        let got = sessions(&open_all(&mut c, &step.frames));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, session_state::PENDING_AUTH);
        let reason = got[0].1.reason.clone().unwrap();
        assert_eq!(
            (reason.code, reason.safe_message.as_str()),
            (error_code::PERMISSION_DENIED, DEVICE_KEY_MISMATCH)
        );
        assert!(
            got[0].1.resume_token.is_empty(),
            "no resume token without authentication"
        );
        assert!(o.resume_store().is_empty());
    }

    #[tokio::test]
    async fn invalid_or_missing_credentials_leave_the_channel_pending() {
        let o = orchestrator(vec![]);
        let (mut c, session, auth, key) = connect(
            CLIENT,
            ClientAuth {
                access_token: "garbage".into(),
                ..Default::default()
            },
        );
        let step = o
            .on_established(facts("c1", &key), &auth, &session)
            .await
            .unwrap();
        let got = sessions(&open_all(&mut c, &step.frames));
        assert_eq!(got[0].0, session_state::PENDING_AUTH);
        assert_eq!(
            got[0].1.reason.as_ref().unwrap().code,
            error_code::AUTH_REQUIRED
        );

        let (mut c, session, auth, key) = connect(CLIENT, ClientAuth::default());
        let step = o
            .on_established(facts("c2", &key), &auth, &session)
            .await
            .unwrap();
        let got = sessions(&open_all(&mut c, &step.frames));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, session_state::PENDING_AUTH);
        assert!(
            got[0].1.reason.is_none(),
            "no credential, no rejection reason"
        );
        assert!(step.rejection.is_none() && step.identity.is_none());
    }

    #[tokio::test]
    async fn wire_authenticate_upgrades_a_pending_channel_and_refuses_account_switches() {
        let o = orchestrator(vec![]);
        let (mut c, session, _auth, key) = connect(CLIENT, ClientAuth::default());
        let request = AuthenticateRequest {
            access_token: token_for(42, &CLIENT),
            device_ref: String::new(),
        };
        let step = o
            .on_authenticate_request(facts("c1", &key), 1, &request, None, &session)
            .await
            .unwrap();
        let messages = open_all(&mut c, &step.frames);
        assert_eq!(
            messages[0].fields,
            Fields::Response {
                request_id: 1,
                method_id: WIRE_AUTHENTICATE_METHOD_ID
            }
        );
        let response = AuthenticateResponse::decode(messages[0].body.as_slice()).unwrap();
        assert_eq!(response.account_ref, "acct_42");
        assert_eq!(
            sessions(&messages)[0].0,
            session_state::AUTHENTICATED,
            "RESPONSE then SESSION(AUTHENTICATED)"
        );
        let identity = step.identity.unwrap();

        let other = AuthenticateRequest {
            access_token: token_for(43, &CLIENT),
            device_ref: String::new(),
        };
        let step = o
            .on_authenticate_request(facts("c1", &key), 2, &other, Some(&identity), &session)
            .await
            .unwrap();
        let messages = open_all(&mut c, &step.frames);
        assert_eq!(messages.len(), 1);
        assert_eq!(
            messages[0].fields,
            Fields::Error {
                request_id: 2,
                method_id: WIRE_AUTHENTICATE_METHOD_ID
            }
        );
        assert_eq!(
            Status::decode(messages[0].body.as_slice()).unwrap().code,
            error_code::PERMISSION_DENIED
        );
        assert_eq!(
            step.identity,
            Some(identity.clone()),
            "the bound identity is kept"
        );

        let bad = AuthenticateRequest {
            access_token: token_for(42, &OTHER_CLIENT),
            device_ref: String::new(),
        };
        let (mut c2, session2, _auth, key2) = connect(CLIENT, ClientAuth::default());
        let step = o
            .on_authenticate_request(facts("c2", &key2), 1, &bad, None, &session2)
            .await
            .unwrap();
        let messages = open_all(&mut c2, &step.frames);
        assert_eq!(messages[0].kind(), crate::wire2::MessageKind::Error);
        assert_eq!(
            Status::decode(messages[0].body.as_slice())
                .unwrap()
                .safe_message,
            DEVICE_KEY_MISMATCH
        );
        assert!(!session2.session.lock().is_authenticated());
    }

    /// Rejects resuming across v2 negotiation modes and permits fresh access-token authentication.
    #[tokio::test]
    async fn resume_requires_the_same_envelope_mode() {
        for was_v2 in [false, true] {
            let capabilities = vec![MESSAGE_ENVELOPE_V2.to_owned()];
            let access_token = token_for(42, &CLIENT);
            let orchestrator = orchestrator(vec![]);
            let (mut old_client, old_session, auth, key) = connect_with_capabilities(
                CLIENT,
                ClientAuth {
                    access_token: access_token.clone(),
                    ..ClientAuth::default()
                },
                if was_v2 {
                    capabilities.clone()
                } else {
                    Vec::new()
                },
            );
            let step = orchestrator
                .on_established(facts("old", &key), &auth, &old_session)
                .await
                .unwrap();
            let resume_token = sessions(&open_all(&mut old_client, &step.frames))[0]
                .1
                .resume_token
                .clone();
            assert!(orchestrator.detach_with_gate(
                "old",
                &old_session,
                ResumeGate::FileTransferOnly
            ));

            let (mut new_client, new_session, auth, key) = connect_with_capabilities(
                CLIENT,
                ClientAuth {
                    access_token,
                    resume_token,
                    ..ClientAuth::default()
                },
                if was_v2 { Vec::new() } else { capabilities },
            );
            let step = orchestrator
                .on_established(facts("new", &key), &auth, &new_session)
                .await
                .unwrap();
            assert!(!step.resumed);
            assert_eq!(step.resume_gate, None);
            assert_eq!(step.identity.unwrap().user_id, 42);
            let messages = open_all(&mut new_client, &step.frames);
            let states = sessions(&messages);
            assert_eq!(
                states[0].1.reason.as_ref().unwrap().safe_message,
                "RESUME_BINDING_MISMATCH"
            );
            assert_eq!(states[0].0, session_state::RESUME_REJECTED);
            assert_eq!(states[1].0, session_state::AUTHENTICATED);
            assert_eq!(states.len(), 2);
        }
    }

    /// Rechecks the application before releasing resumed traffic or accepting deferred credentials.
    #[tokio::test]
    async fn rejects_resume_and_deferred_auth_after_the_host_binding_changes() {
        let allowed = Arc::new(AtomicBool::new(true));
        let orchestrator = Wire2SessionAuth::new(Arc::new(FakeTokens {
            revoked: Vec::new(),
            allow_application: Some(allowed.clone()),
        }));
        let access_token = token_for(42, &CLIENT);
        let capabilities = vec![MESSAGE_ENVELOPE_V2.to_owned()];
        let (mut client, session, auth, key) = connect_with_capabilities(
            CLIENT,
            ClientAuth {
                access_token: access_token.clone(),
                ..Default::default()
            },
            capabilities.clone(),
        );
        let established = orchestrator
            .on_established(facts("old", &key), &auth, &session)
            .await
            .unwrap();
        let resume_token = sessions(&open_all(&mut client, &established.frames))[0]
            .1
            .resume_token
            .clone();
        assert!(orchestrator.detach_with_gate("old", &session, ResumeGate::FileTransferOnly));

        allowed.store(false, Ordering::SeqCst);
        let (mut client, session, auth, key) = connect_with_capabilities(
            CLIENT,
            ClientAuth {
                resume_token,
                ..Default::default()
            },
            capabilities,
        );
        let rejected = orchestrator
            .on_established(facts("new", &key), &auth, &session)
            .await
            .unwrap();
        assert!(rejected.identity.is_none());
        let states = sessions(&open_all(&mut client, &rejected.frames));
        assert_eq!(states.len(), 2);
        assert_eq!(states[0].0, session_state::RESUME_REJECTED);
        assert_eq!(
            states[0].1.reason.as_ref().unwrap().safe_message,
            "RESUME_BINDING_MISMATCH"
        );
        assert_eq!(states[1].0, session_state::PENDING_AUTH);

        let deferred = orchestrator
            .on_authenticate_request(
                facts("new", &key),
                1,
                &AuthenticateRequest {
                    access_token,
                    ..Default::default()
                },
                None,
                &session,
            )
            .await
            .unwrap();
        assert!(deferred.identity.is_none());
        assert_eq!(
            deferred.rejection.unwrap().safe_message,
            credentials_rejected().safe_message
        );
        assert!(!session.session.lock().is_authenticated());
    }

    #[tokio::test]
    async fn resume_rebinds_the_identity_replays_pushes_and_rotates_the_token() {
        let o = orchestrator(vec![]);
        let (mut c, session, auth, key) = connect(
            CLIENT,
            ClientAuth {
                access_token: token_for(42, &CLIENT),
                ..Default::default()
            },
        );
        let step = o
            .on_established(facts("c1", &key), &auth, &session)
            .await
            .unwrap();
        let token = sessions(&open_all(&mut c, &step.frames))[0]
            .1
            .resume_token
            .clone();
        // two pushes delivered, the client saw only the first
        for b in 1..=2u8 {
            let push = WireMessage::new(
                Fields::Push {
                    push_seq: 0,
                    update_id: 9,
                },
                vec![b],
            )
            .encode_unchecked_fields()
            .unwrap();
            let frames = session.session.lock().seal_bytes(&push).unwrap();
            if b == 1 {
                open_all(&mut c, &frames);
            }
        }
        assert!(o.detach("c1", &session));

        let (mut c2, session2, auth2, key2) = connect(
            CLIENT,
            ClientAuth {
                resume_token: token.clone(),
                last_acked_push_seq: 1,
                ..Default::default()
            },
        );
        let step = o
            .on_established(facts("c2", &key2), &auth2, &session2)
            .await
            .unwrap();
        assert!(step.resumed);
        assert_eq!(step.identity.as_ref().map(|i| i.user_id), Some(42));
        let messages = open_all(&mut c2, &step.frames);
        let (state, body) = &sessions(&messages)[0];
        assert_eq!(*state, session_state::RESUMED);
        assert_eq!(body.replay_from_push_seq, 2);
        assert_eq!(body.resume_token.len(), 32);
        assert_ne!(body.resume_token, token, "rotated");
        let pushes: Vec<_> = messages
            .iter()
            .filter(|m| matches!(m.fields, Fields::Push { .. }))
            .collect();
        assert_eq!(pushes.len(), 1);
        assert_eq!(
            (pushes[0].fields, pushes[0].body.clone()),
            (
                Fields::Push {
                    push_seq: 2,
                    update_id: 9
                },
                vec![2]
            )
        );

        // single use: presenting the old token again is rejected and falls back to PENDING_AUTH
        let (mut c3, session3, auth3, key3) = connect(
            CLIENT,
            ClientAuth {
                resume_token: token,
                ..Default::default()
            },
        );
        let step = o
            .on_established(facts("c3", &key3), &auth3, &session3)
            .await
            .unwrap();
        let got = sessions(&open_all(&mut c3, &step.frames));
        assert_eq!(
            got.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
            vec![session_state::RESUME_REJECTED, session_state::PENDING_AUTH]
        );
        assert!(step.identity.is_none());
    }

    #[tokio::test]
    async fn rejected_resume_falls_back_to_the_access_token_and_revocation_blocks_resume() {
        let o = orchestrator(vec![42]);
        let (mut c, session, auth, key) = connect(
            CLIENT,
            ClientAuth {
                access_token: token_for(42, &CLIENT),
                ..Default::default()
            },
        );
        let step = o
            .on_established(facts("c1", &key), &auth, &session)
            .await
            .unwrap();
        let token = sessions(&open_all(&mut c, &step.frames))[0]
            .1
            .resume_token
            .clone();
        o.detach("c1", &session);
        let (mut c2, session2, auth2, key2) = connect(
            CLIENT,
            ClientAuth {
                resume_token: token,
                access_token: token_for(42, &CLIENT),
                ..Default::default()
            },
        );
        let step = o
            .on_established(facts("c2", &key2), &auth2, &session2)
            .await
            .unwrap();
        let got = sessions(&open_all(&mut c2, &step.frames));
        assert_eq!(
            got.iter().map(|(s, _)| *s).collect::<Vec<_>>(),
            vec![session_state::RESUME_REJECTED, session_state::AUTHENTICATED],
            "revoked session: resume rejected, then the access token path decides"
        );
        assert!(!step.resumed);
    }

    #[tokio::test]
    async fn a_resume_token_from_another_device_key_is_rejected() {
        let o = orchestrator(vec![]);
        let (mut c, session, auth, key) = connect(
            CLIENT,
            ClientAuth {
                access_token: token_for(42, &CLIENT),
                ..Default::default()
            },
        );
        let step = o
            .on_established(facts("c1", &key), &auth, &session)
            .await
            .unwrap();
        let token = sessions(&open_all(&mut c, &step.frames))[0]
            .1
            .resume_token
            .clone();
        o.detach("c1", &session);
        let (mut c2, session2, auth2, key2) = connect(
            OTHER_CLIENT,
            ClientAuth {
                resume_token: token,
                ..Default::default()
            },
        );
        let step = o
            .on_established(facts("c2", &key2), &auth2, &session2)
            .await
            .unwrap();
        let got = sessions(&open_all(&mut c2, &step.frames));
        assert_eq!(got[0].0, session_state::RESUME_REJECTED);
        assert_eq!(
            got[0].1.reason.as_ref().unwrap().safe_message,
            "RESUME_BINDING_MISMATCH"
        );
        assert!(step.identity.is_none());
    }
}
