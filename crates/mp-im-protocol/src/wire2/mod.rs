//! wire2 — the mp-platform IM transport security layer (ADR-0019, `detailed-design/wire/wire2-spec.md`).
//!
//! Replaces the retired upstream layer (raw X25519 output used as AES-256-IGE key, no KDF, no MAC, plaintext
//! ServerHello key, MCAV v1 header) with:
//!
//! | Layer | Module |
//! |---|---|
//! | L2 frames (12-byte header, magic 0xAB57, header-first limits, MCAV rejection) | [`frame`] |
//! | Prologue TLVs bound into the Noise hash | [`prologue`] |
//! | L1 `Noise_XK_25519_ChaChaPoly_SHA256` handshake + AEAD transport, nonces, rekey | [`noise`] |
//! | Server static keys, key_id, key-set, rotation | [`keys`] |
//! | Record fragmentation | [`record`] |
//! | L3 messages (REQUEST … SESSION), extensions, bounded zstd | [`message`], [`compress`] |
//! | Control payloads (ClientOffer/ServerAccept/ClientAuth/SessionState/Status) | [`control`] |
//! | Message object validation (sender_kind, A2A) | [`message_object`] |
//! | Sans-IO client/server sessions | [`session`] |
//! | Async adapters over [`crate::transport::Connection`] | [`channel`] |
//! | PENDING_AUTH allowlist, device ↔ static-key binding, `wire.Authenticate`, SESSION builders | [`auth`] |
//! | Single-use `resume_token`s and push replay state (SESSION RESUMED) | [`resume`] |
//!
//! Method ids in REQUEST/RESPONSE are the Uk `ApiMethodId` numbers (i32 viewed as u32) per the ADR-0019
//! method-number decision; the REQUEST body is the Uk `ApiRequest` envelope so the existing handler dispatch is
//! unchanged.

pub mod auth;
pub mod channel;
pub mod compress;
pub mod control;
pub mod endpoint;
pub mod frame;
pub mod keys;
pub mod message;
pub mod message_object;
pub mod noise;
pub mod prologue;
pub mod reactions;
pub mod reason;
pub mod record;
pub mod resume;
pub mod retraction;
pub mod session;
pub mod uk;

#[cfg(test)]
mod session_tests;
#[cfg(test)]
mod vector_tests;

pub use channel::{FrameAccumulator, SealingConnection};
pub use endpoint::{
    device_id_for_static_key, ClientEndpoint, ClientEvent, ServerEndpoint, ServerEvent,
    ServerFailure, SessionHandle,
};
pub use keys::{KeyState, PinnedServerKey, ServerKeySet, ServerStaticKey, SignedKeySet};
pub use message::{Fields, MessageKind, WireMessage};
pub use prologue::TransportKind;
pub use reason::{WireError, WireReason, WireResult};
pub use session::{AcceptPolicy, ClientHandshakeConfig, DefaultAcceptPolicy, PushResumeState};
