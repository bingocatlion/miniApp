//! IM message object with `sender_kind` and the Bot chain envelope (wire2-spec §18, `im.v1.MessageObject`).
//!
//! Field numbers equal the frozen lock entries (`im.v1.MessageObject`, `common.v1.BotChain`).
//! [`validate_message_object`] enforces the message shape and the F5 client submission rules.

/// `google.protobuf.Timestamp`.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Timestamp {
    /// Seconds since the epoch.
    #[prost(int64, tag = "1")]
    pub seconds: i64,
    /// Nanoseconds.
    #[prost(int32, tag = "2")]
    pub nanos: i32,
}

/// `common.v1.BotChain`.
#[derive(Clone, PartialEq, prost::Message)]
pub struct BotChain {
    /// Causing message/event ref.
    #[prost(string, tag = "1")]
    pub causation_ref: String,
    /// Root trigger ref.
    #[prost(string, tag = "2")]
    pub root_trigger_ref: String,
    /// Bot hop count (0..=4).
    #[prost(int32, tag = "3")]
    pub hop_count: i32,
    /// Originating run (`run_…`).
    #[prost(string, tag = "4")]
    pub origin_run_ref: String,
    /// 0 NONE, 1 REPLY, 2 HANDOFF.
    #[prost(int32, tag = "5")]
    pub intent: i32,
}

/// `im.v1.MessageObject`.
#[derive(Clone, PartialEq, prost::Message)]
pub struct MessageObject {
    /// `msg_…`.
    #[prost(string, tag = "1")]
    pub message_ref: String,
    /// `conv_…`.
    #[prost(string, tag = "2")]
    pub conversation_ref: String,
    /// Conversation sequence (> 0).
    #[prost(int64, tag = "3")]
    pub seq: i64,
    /// 1 HUMAN, 2 BOT, 3 SYSTEM; 4 is reserved and never reused (AB-H-29).
    #[prost(int32, tag = "4")]
    pub sender_kind: i32,
    /// Sender ref.
    #[prost(string, tag = "5")]
    pub sender_ref: String,
    /// Sender idempotency key.
    #[prost(string, tag = "6")]
    pub client_message_id: String,
    /// Edit revision.
    #[prost(int64, tag = "7")]
    pub revision: i64,
    /// Send time.
    #[prost(message, optional, tag = "8")]
    pub sent_at: Option<Timestamp>,
    /// Content envelope.
    #[prost(bytes = "vec", tag = "9")]
    pub content_envelope: Vec<u8>,
    /// Reply target.
    #[prost(string, tag = "10")]
    pub reply_to_ref: String,
    /// Bot chain envelope (BOT only).
    #[prost(message, optional, tag = "11")]
    pub bot_chain: Option<BotChain>,
    /// 0 PLAIN, 1 E2EE (reserved).
    #[prost(int32, tag = "12")]
    pub encryption_mode: i32,
    /// `bot_…` (BOT only).
    #[prost(string, tag = "13")]
    pub bot_identity_ref: String,
    /// Edit time.
    #[prost(message, optional, tag = "14")]
    pub edited_at: Option<Timestamp>,
    /// Recalled flag.
    #[prost(bool, tag = "15")]
    pub recalled: bool,
}

/// Who submitted the object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Server-assigned object.
    Server,
    /// Client-submitted object.
    Client,
}

/// Validation context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidationContext {
    /// Origin of the object.
    pub origin: Origin,
    /// HANDOFF hop limit (platform default 1).
    pub hop_limit: i32,
}

impl Default for ValidationContext {
    fn default() -> Self {
        Self {
            origin: Origin::Server,
            hop_limit: 1,
        }
    }
}

/// Validate a message object; `None` when valid, else the catalog error code name.
pub fn validate_message_object(
    object: &MessageObject,
    ctx: &ValidationContext,
) -> Option<&'static str> {
    const VALIDATION_FAILED: &str = "VALIDATION_FAILED";
    let kind = object.sender_kind;
    // 4 (the former AGENT kind) is reserved and never reused: the legacy bot and agent are one Bot role (AB-H-29).
    if !(SENDER_HUMAN..=SENDER_SYSTEM).contains(&kind) {
        return Some(VALIDATION_FAILED);
    }
    if ctx.origin == Origin::Client && kind != SENDER_HUMAN {
        return Some("PERMISSION_DENIED");
    }
    if ctx.origin == Origin::Client && object.encryption_mode != 0 {
        return Some(VALIDATION_FAILED);
    }
    if !is_ref(&object.message_ref, &["msg"])
        || !is_ref(&object.conversation_ref, &["conv"])
        || object.seq <= 0
    {
        return Some(VALIDATION_FAILED);
    }
    if kind == SENDER_HUMAN && !is_ref(&object.sender_ref, &["acct"]) {
        return Some(VALIDATION_FAILED);
    }
    let automated = kind == SENDER_BOT;
    if kind == SENDER_BOT && !is_ref(&object.bot_identity_ref, &["bot"]) {
        return Some(VALIDATION_FAILED);
    }
    if kind != SENDER_BOT && !object.bot_identity_ref.is_empty() {
        return Some(VALIDATION_FAILED);
    }
    match (&object.bot_chain, automated) {
        (None, true) => Some(VALIDATION_FAILED),
        (None, false) => None,
        (Some(_), false) => Some(VALIDATION_FAILED),
        (Some(a), true) => {
            if !(INTENT_NONE..=INTENT_HANDOFF).contains(&a.intent)
                || !is_ref(&a.causation_ref, &[])
                || !is_ref(&a.root_trigger_ref, &[])
                || !is_ref(&a.origin_run_ref, &["run"])
                || !(0..=HOP_COUNT_MAX).contains(&a.hop_count)
            {
                return Some(VALIDATION_FAILED);
            }
            if a.intent == INTENT_HANDOFF && a.hop_count >= ctx.hop_limit {
                return Some("BOT_HOP_LIMIT_EXCEEDED");
            }
            None
        }
    }
}

/// sender_kind HUMAN.
pub const SENDER_HUMAN: i32 = 1;
/// sender_kind BOT (a published Bot speaking through its BotIdentity).
pub const SENDER_BOT: i32 = 2;
/// sender_kind SYSTEM.
pub const SENDER_SYSTEM: i32 = 3;
/// Bot chain intent NONE.
pub const INTENT_NONE: i32 = 0;
/// Bot chain intent REPLY (never triggers another Bot).
pub const INTENT_REPLY: i32 = 1;
/// Bot chain intent HANDOFF (the only intent that may trigger another Bot).
pub const INTENT_HANDOFF: i32 = 2;
/// Configurable hop ceiling (ADR-0015).
pub const HOP_COUNT_MAX: i32 = 4;

/// Typed ref `<3-4 lowercase letters>_<26 Crockford base32 chars>` with an optional allowed prefix list.
fn is_ref(value: &str, prefixes: &[&str]) -> bool {
    let Some((prefix, body)) = value.split_once('_') else {
        return false;
    };
    let prefix_ok =
        (3..=4).contains(&prefix.len()) && prefix.bytes().all(|b| b.is_ascii_lowercase());
    let body_ok = body.len() == 26 && body.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'h' | b'j' | b'k' | b'm' | b'n' | b'p'..=b't' | b'v'..=b'z'));
    prefix_ok && body_ok && (prefixes.is_empty() || prefixes.contains(&prefix))
}

#[cfg(test)]
mod bot_unified_tests {
    //! AB-H-29 (user decisions 2026-10-29): sender_kind 4 is reserved and never reused; hop errors use the Bot name.
    use super::*;

    /// A valid server-side bot message with a handoff chain at hop 0.
    fn bot_message(sender_kind: i32, hop_count: i32) -> MessageObject {
        MessageObject {
            message_ref: "msg_01k8xq3v6m0000000000000000".into(),
            conversation_ref: "conv_01k8xq3v6m0000000000000000".into(),
            seq: 1,
            sender_kind,
            sender_ref: String::new(),
            bot_identity_ref: if sender_kind == SENDER_BOT {
                "bot_01k8xq3v6m0000000000000000".into()
            } else {
                String::new()
            },
            bot_chain: Some(BotChain {
                causation_ref: "msg_01k8xq3v6m0000000000000001".into(),
                root_trigger_ref: "msg_01k8xq3v6m0000000000000002".into(),
                hop_count,
                origin_run_ref: "run_01k8xq3v6m0000000000000000".into(),
                intent: INTENT_HANDOFF,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn reserved_sender_kind_four_is_a_validation_failure() {
        assert_eq!(
            validate_message_object(&bot_message(4, 0), &ValidationContext::default()),
            Some("VALIDATION_FAILED")
        );
    }

    #[test]
    fn hop_limit_uses_the_bot_error_code() {
        assert_eq!(
            validate_message_object(&bot_message(SENDER_BOT, 1), &ValidationContext::default()),
            Some("BOT_HOP_LIMIT_EXCEEDED")
        );
        assert_eq!(
            validate_message_object(&bot_message(SENDER_BOT, 0), &ValidationContext::default()),
            None,
            "sample is valid at hop 0"
        );
    }

    #[test]
    fn client_message_rejects_reserved_and_unknown_encryption_modes() {
        let mut message = MessageObject {
            message_ref: "msg_01m5tr3g00e4z946vyhb2ynp2f".into(),
            conversation_ref: "conv_01m5tr3g00fqht19cn7xhh24er".into(),
            seq: 1,
            sender_kind: SENDER_HUMAN,
            sender_ref: "acct_01m5tr3g00e9v8sc4294vzza8c".into(),
            ..Default::default()
        };
        let context = ValidationContext {
            origin: Origin::Client,
            ..Default::default()
        };
        assert_eq!(validate_message_object(&message, &context), None);
        for mode in [1, 2, -1] {
            message.encryption_mode = mode;
            assert_eq!(
                validate_message_object(&message, &context),
                Some("VALIDATION_FAILED"),
                "unsupported encryption mode {mode}"
            );
        }
    }

    #[test]
    fn bot_hop_error_keeps_wire_number_134() {
        assert_eq!(
            super::super::control::error_code::from_catalog("BOT_HOP_LIMIT_EXCEEDED"),
            Some(134)
        );
        // built by concat! so the repository rename tool (scripts/dd/bot-rename.mjs) leaves the retired name alone
        assert_eq!(
            super::super::control::error_code::from_catalog(concat!(
                "AGENT",
                "_HOP_LIMIT_EXCEEDED"
            )),
            None,
            "retired name"
        );
    }
}
