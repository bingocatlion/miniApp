//! Compatibility privacy rule RPCs and their native storage boundary.

use std::collections::BTreeSet;

use im_protocol::protocol::{
    account_privacy_rules, input_privacy_key, input_privacy_rule, privacy_rule, user,
    AccountGetPrivacyRequest, AccountGetPrivacyResponse, AccountPrivacyRules,
    AccountPrivacyRulesCtor, AccountSetPrivacyRequest, AccountSetPrivacyResponse, InputPrivacyKey,
    InputPrivacyRule, PrivacyRule, PrivacyValueAllowAllCtor, PrivacyValueAllowBotsCtor,
    PrivacyValueAllowChatParticipantsCtor, PrivacyValueAllowCloseFriendsCtor,
    PrivacyValueAllowContactsCtor, PrivacyValueAllowPremiumCtor, PrivacyValueAllowUsersCtor,
    PrivacyValueDisallowAllCtor, PrivacyValueDisallowBotsCtor,
    PrivacyValueDisallowChatParticipantsCtor, PrivacyValueDisallowContactsCtor,
    PrivacyValueDisallowUsersCtor, User, UserEmptyCtor,
};
use im_protocol::{ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use super::user_profile::extract_input_user_id;

/// A legacy rule in the format stored by the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredPrivacyRule {
    pub variant: String,
    pub user_ids: Vec<i64>,
    pub chat_ids: Vec<i64>,
}

/// Reads and replaces all stored rules for one authenticated account and privacy key.
pub trait PrivacyStore {
    /// Returns the current rules in their authoritative order.
    fn read_rules(&self, user_id: i64, key: &str) -> ProtocolResult<Vec<StoredPrivacyRule>>;

    /// Replaces the rule list as one repository operation.
    fn replace_rules(
        &self,
        user_id: i64,
        key: String,
        rules: Vec<StoredPrivacyRule>,
    ) -> ProtocolResult<()>;
}

/// Reads and projects the requested privacy key.
pub fn get_privacy(
    host: &impl PrivacyStore,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let caller = caller_id(context)?;
    let request = AccountGetPrivacyRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let key = decode_key(request.key.as_ref())?;
    let persisted = host.read_rules(caller, &key)?;
    tracing::debug!(
        key,
        count = persisted.len(),
        "read compatibility privacy rules"
    );
    Ok(AccountGetPrivacyResponse {
        result: Some(project_rules(&persisted)),
    }
    .encode_to_vec())
}

/// Validates the complete rule list, persists it and projects the resulting rules.
pub fn set_privacy(
    host: &impl PrivacyStore,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let caller = caller_id(context)?;
    let request = AccountSetPrivacyRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let key = decode_key(request.key.as_ref())?;
    let rules: Vec<_> = request
        .rules
        .iter()
        .map(|rule| {
            privacy_rule_from_input(rule).ok_or_else(|| ProtocolError::RpcError {
                code: 400,
                message: "invalid privacy rule".into(),
            })
        })
        .collect::<ProtocolResult<_>>()?;
    tracing::debug!(
        key,
        count = rules.len(),
        "replace compatibility privacy rules"
    );
    host.replace_rules(caller, key.clone(), rules)?;
    let persisted = host.read_rules(caller, &key)?;
    Ok(AccountSetPrivacyResponse {
        result: Some(project_rules(&persisted)),
    }
    .encode_to_vec())
}

/// Rejects unauthenticated requests before looking up any user state.
fn caller_id(context: &RpcContext) -> ProtocolResult<i64> {
    context
        .user_id()
        .ok_or_else(|| ProtocolError::AuthenticationFailed("missing user_id".into()))
}

/// Rejects absent keys before a native storage operation.
fn decode_key(key: Option<&InputPrivacyKey>) -> ProtocolResult<String> {
    key.and_then(privacy_key_to_storage_key)
        .ok_or_else(|| ProtocolError::RpcError {
            code: 400,
            message: "invalid privacy key".into(),
        })
}

/// Builds the reply from the stored order and a sorted list of referenced users.
fn project_rules(persisted: &[StoredPrivacyRule]) -> AccountPrivacyRules {
    let users: BTreeSet<_> = persisted
        .iter()
        .flat_map(|rule| rule.user_ids.iter().copied())
        .filter(|id| *id > 0)
        .collect();
    AccountPrivacyRules {
        kind: Some(account_privacy_rules::Kind::AccountPrivacyRules(
            AccountPrivacyRulesCtor {
                rules: persisted
                    .iter()
                    .filter_map(tl_privacy_rule_from_entity)
                    .collect(),
                chats: Vec::new(),
                users: users
                    .into_iter()
                    .map(|id| User {
                        kind: Some(user::Kind::UserEmpty(UserEmptyCtor { id })),
                    })
                    .collect(),
            },
        )),
    }
}

/// Maps an input key to the unchanged repository identifier.
fn privacy_key_to_storage_key(key: &InputPrivacyKey) -> Option<String> {
    match key.kind.as_ref()? {
        input_privacy_key::Kind::InputPrivacyKeyStatusTimestamp(_) => Some("status_timestamp"),
        input_privacy_key::Kind::InputPrivacyKeyChatInvite(_) => Some("chat_invite"),
        input_privacy_key::Kind::InputPrivacyKeyPhoneCall(_) => Some("phone_call"),
        input_privacy_key::Kind::InputPrivacyKeyPhoneP2P(_) => Some("phone_p2p"),
        input_privacy_key::Kind::InputPrivacyKeyForwards(_) => Some("forwards"),
        input_privacy_key::Kind::InputPrivacyKeyProfilePhoto(_) => Some("profile_photo"),
        input_privacy_key::Kind::InputPrivacyKeyPhoneNumber(_) => Some("phone_number"),
        input_privacy_key::Kind::InputPrivacyKeyAddedByPhone(_) => Some("added_by_phone"),
        input_privacy_key::Kind::InputPrivacyKeyVoiceMessages(_) => Some("voice_messages"),
        input_privacy_key::Kind::InputPrivacyKeyAbout(_) => Some("about"),
        input_privacy_key::Kind::InputPrivacyKeyBirthday(_) => Some("birthday"),
        input_privacy_key::Kind::InputPrivacyKeyStarGiftsAutoSave(_) => {
            Some("star_gifts_auto_save")
        }
        input_privacy_key::Kind::InputPrivacyKeyNoPaidMessages(_) => Some("no_paid_messages"),
        input_privacy_key::Kind::InputPrivacyKeySavedMusic(_) => Some("saved_music"),
    }
    .map(str::to_string)
}

/// Converts one supported request rule to the existing persisted shape.
fn privacy_rule_from_input(rule: &InputPrivacyRule) -> Option<StoredPrivacyRule> {
    let entity = match rule.kind.as_ref()? {
        input_privacy_rule::Kind::InputPrivacyValueAllowContacts(_) => StoredPrivacyRule {
            variant: "allow_contacts".to_string(),
            user_ids: vec![],
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueAllowAll(_) => StoredPrivacyRule {
            variant: "allow_all".to_string(),
            user_ids: vec![],
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueAllowUsers(v) => StoredPrivacyRule {
            variant: "allow_users".to_string(),
            user_ids: v
                .users
                .iter()
                .filter_map(extract_input_user_id)
                .filter(|id| *id > 0)
                .collect(),
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueDisallowContacts(_) => StoredPrivacyRule {
            variant: "disallow_contacts".to_string(),
            user_ids: vec![],
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueDisallowAll(_) => StoredPrivacyRule {
            variant: "disallow_all".to_string(),
            user_ids: vec![],
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueDisallowUsers(v) => StoredPrivacyRule {
            variant: "disallow_users".to_string(),
            user_ids: v
                .users
                .iter()
                .filter_map(extract_input_user_id)
                .filter(|id| *id > 0)
                .collect(),
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueAllowChatParticipants(v) => StoredPrivacyRule {
            variant: "allow_chat_participants".to_string(),
            user_ids: vec![],
            chat_ids: v.chats.clone(),
        },
        input_privacy_rule::Kind::InputPrivacyValueDisallowChatParticipants(v) => {
            StoredPrivacyRule {
                variant: "disallow_chat_participants".to_string(),
                user_ids: vec![],
                chat_ids: v.chats.clone(),
            }
        }
        input_privacy_rule::Kind::InputPrivacyValueAllowCloseFriends(_) => StoredPrivacyRule {
            variant: "allow_close_friends".to_string(),
            user_ids: vec![],
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueAllowPremium(_) => StoredPrivacyRule {
            variant: "allow_premium".to_string(),
            user_ids: vec![],
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueAllowBots(_) => StoredPrivacyRule {
            variant: "allow_bots".to_string(),
            user_ids: vec![],
            chat_ids: vec![],
        },
        input_privacy_rule::Kind::InputPrivacyValueDisallowBots(_) => StoredPrivacyRule {
            variant: "disallow_bots".to_string(),
            user_ids: vec![],
            chat_ids: vec![],
        },
    };
    Some(entity)
}

/// Projects supported persisted variants to their legacy wire types.
fn tl_privacy_rule_from_entity(rule: &StoredPrivacyRule) -> Option<PrivacyRule> {
    let kind = match rule.variant.as_str() {
        "allow_contacts" => {
            privacy_rule::Kind::PrivacyValueAllowContacts(PrivacyValueAllowContactsCtor {})
        }
        "allow_all" => privacy_rule::Kind::PrivacyValueAllowAll(PrivacyValueAllowAllCtor {}),
        "allow_users" => privacy_rule::Kind::PrivacyValueAllowUsers(PrivacyValueAllowUsersCtor {
            users: rule.user_ids.clone(),
        }),
        "disallow_contacts" => {
            privacy_rule::Kind::PrivacyValueDisallowContacts(PrivacyValueDisallowContactsCtor {})
        }
        "disallow_all" => {
            privacy_rule::Kind::PrivacyValueDisallowAll(PrivacyValueDisallowAllCtor {})
        }
        "disallow_users" => {
            privacy_rule::Kind::PrivacyValueDisallowUsers(PrivacyValueDisallowUsersCtor {
                users: rule.user_ids.clone(),
            })
        }
        "allow_chat_participants" => privacy_rule::Kind::PrivacyValueAllowChatParticipants(
            PrivacyValueAllowChatParticipantsCtor {
                chats: rule.chat_ids.clone(),
            },
        ),
        "disallow_chat_participants" => privacy_rule::Kind::PrivacyValueDisallowChatParticipants(
            PrivacyValueDisallowChatParticipantsCtor {
                chats: rule.chat_ids.clone(),
            },
        ),
        "allow_close_friends" => {
            privacy_rule::Kind::PrivacyValueAllowCloseFriends(PrivacyValueAllowCloseFriendsCtor {})
        }
        "allow_premium" => {
            privacy_rule::Kind::PrivacyValueAllowPremium(PrivacyValueAllowPremiumCtor {})
        }
        "allow_bots" => privacy_rule::Kind::PrivacyValueAllowBots(PrivacyValueAllowBotsCtor {}),
        "disallow_bots" => {
            privacy_rule::Kind::PrivacyValueDisallowBots(PrivacyValueDisallowBotsCtor {})
        }
        _ => return None,
    };
    Some(PrivacyRule { kind: Some(kind) })
}

#[cfg(test)]
mod tests;
