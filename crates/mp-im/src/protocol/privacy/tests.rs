use std::cell::RefCell;

use im_protocol::protocol::{
    account_privacy_rules, input_privacy_key, input_privacy_rule, input_user, privacy_rule, user,
    AccountGetPrivacyRequest, AccountGetPrivacyResponse, AccountSetPrivacyRequest,
    AccountSetPrivacyResponse, ApiMethodId, InputPrivacyKey, InputPrivacyKeyStatusTimestampCtor,
    InputPrivacyRule, InputPrivacyValueAllowUsersCtor, InputUser, InputUserCtor,
};
use im_protocol::ProtocolError;
use prost::Message;

use super::*;

#[derive(Default)]
struct Store(RefCell<Vec<&'static str>>);

impl PrivacyStore for Store {
    /// Returns authoritative persisted rules rather than the original input list.
    fn read_rules(&self, user_id: i64, key: &str) -> ProtocolResult<Vec<StoredPrivacyRule>> {
        assert_eq!((user_id, key), (42, "status_timestamp"));
        self.0.borrow_mut().push("read");
        Ok(vec![
            StoredPrivacyRule {
                variant: "allow_users".into(),
                user_ids: vec![8, 2, 8],
                chat_ids: vec![],
            },
            StoredPrivacyRule {
                variant: "disallow_all".into(),
                user_ids: vec![],
                chat_ids: vec![],
            },
        ])
    }

    /// Checks that validation filtered invalid IDs without changing order or duplicates.
    fn replace_rules(
        &self,
        user_id: i64,
        key: String,
        rules: Vec<StoredPrivacyRule>,
    ) -> ProtocolResult<()> {
        assert_eq!((user_id, key.as_str()), (42, "status_timestamp"));
        assert_eq!(
            rules,
            [StoredPrivacyRule {
                variant: "allow_users".into(),
                user_ids: vec![5, 2, 5],
                chat_ids: vec![]
            }]
        );
        self.0.borrow_mut().push("replace");
        Ok(())
    }
}

/// Builds an authenticated account context for the selected privacy method.
fn context(method: ApiMethodId) -> RpcContext {
    RpcContext::builder()
        .connection_id("privacy-rules".into())
        .session_id(1)
        .request_id(1)
        .method_id(method as i32)
        .device_id(1)
        .user_id(Some(42))
        .build()
}

/// Verifies validation before mutation and projection from the exact native readback.
#[test]
fn should_validate_privacy_replacements_and_project_the_persisted_rules() {
    let store = Store::default();
    let key = InputPrivacyKey {
        kind: Some(input_privacy_key::Kind::InputPrivacyKeyStatusTimestamp(
            InputPrivacyKeyStatusTimestampCtor {},
        )),
    };
    let requested = InputPrivacyRule {
        kind: Some(input_privacy_rule::Kind::InputPrivacyValueAllowUsers(
            InputPrivacyValueAllowUsersCtor {
                users: [5, 0, 2, 5]
                    .into_iter()
                    .map(|user_id| InputUser {
                        kind: Some(input_user::Kind::InputUser(InputUserCtor {
                            user_id,
                            ..Default::default()
                        })),
                    })
                    .collect(),
            },
        )),
    };
    let write = context(ApiMethodId::ApiAccountSetprivacy);
    let invalid = AccountSetPrivacyRequest {
        key: Some(key.clone()),
        rules: vec![requested.clone(), InputPrivacyRule { kind: None }],
    };
    assert!(
        matches!(set_privacy(&store, &write, &invalid.encode_to_vec()),
        Err(ProtocolError::RpcError { code: 400, message }) if message == "invalid privacy rule")
    );
    assert!(store.0.borrow().is_empty());

    let request = AccountSetPrivacyRequest {
        key: Some(key.clone()),
        rules: vec![requested],
    };
    let encoded = set_privacy(&store, &write, &request.encode_to_vec()).unwrap();
    let actual = AccountSetPrivacyResponse::decode(encoded.as_slice())
        .unwrap()
        .result
        .unwrap();
    assert_eq!(*store.0.borrow(), ["replace", "read"]);
    let Some(account_privacy_rules::Kind::AccountPrivacyRules(reply)) = &actual.kind else {
        panic!("expected persisted privacy rules");
    };
    assert_eq!(reply.rules.len(), 2);
    assert!(
        matches!(&reply.rules[0].kind, Some(privacy_rule::Kind::PrivacyValueAllowUsers(rule)) if rule.users == [8, 2, 8])
    );
    let users: Vec<_> = reply
        .users
        .iter()
        .map(|item| {
            let Some(user::Kind::UserEmpty(id)) = &item.kind else {
                panic!("expected an empty user")
            };
            id.id
        })
        .collect();
    assert_eq!(users, [2, 8]);

    let read = context(ApiMethodId::ApiAccountGetprivacy);
    let request = AccountGetPrivacyRequest { key: Some(key) };
    let encoded = get_privacy(&store, &read, &request.encode_to_vec()).unwrap();
    assert_eq!(
        AccountGetPrivacyResponse::decode(encoded.as_slice())
            .unwrap()
            .result,
        Some(actual)
    );
    assert_eq!(*store.0.borrow(), ["replace", "read", "read"]);
}
