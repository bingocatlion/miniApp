use mp_im_protocol::protocol::{
    peer_notify_settings, peer_settings, user_full, AccountUpdateProfileRequest,
    ApiInvokeModeValue, ApiMethodId, ApiRequest, PeerNotifySettings, PeerNotifySettingsCtor,
    PeerSettings, PeerSettingsCtor, UserFull, UserFullCtor,
};
use prost::Message;

#[test]
fn account_update_profile_roundtrip_preserves_extended_basic_fields() {
    let request = AccountUpdateProfileRequest {
        first_name: Some("Alice".to_string()),
        last_name: Some("Wonder".to_string()),
        about: Some("hello".to_string()),
        gender: Some("female".to_string()),
        age: Some(23),
        region: Some("CN-Guangdong".to_string()),
    };

    let encoded = request.encode_to_vec();
    let decoded = AccountUpdateProfileRequest::decode(encoded.as_slice())
        .expect("decode AccountUpdateProfileRequest");

    assert_eq!(decoded.first_name.as_deref(), Some("Alice"));
    assert_eq!(decoded.last_name.as_deref(), Some("Wonder"));
    assert_eq!(decoded.about.as_deref(), Some("hello"));
    assert_eq!(decoded.gender.as_deref(), Some("female"));
    assert_eq!(decoded.age, Some(23));
    assert_eq!(decoded.region.as_deref(), Some("CN-Guangdong"));
}

#[test]
fn api_request_roundtrip_preserves_account_update_profile_payload() {
    let payload = AccountUpdateProfileRequest {
        first_name: Some("A".to_string()),
        last_name: None,
        about: None,
        gender: Some("male".to_string()),
        age: Some(18),
        region: Some("US-CA".to_string()),
    }
    .encode_to_vec();

    let api_request = ApiRequest {
        request_id: 1,
        method: "account.updateProfile".to_string(),
        method_id: ApiMethodId::ApiAccountUpdateprofile as i32,
        params: payload.clone(),
        request_time: 1_739_795_200,
        timeout: 30,
        app_id: 0,
        invoke_mode: ApiInvokeModeValue::ApiInvokeModeDefault as i32,
        invoke_layer: 0,
        invoke_scope: None,
    };
    let encoded = api_request.encode_to_vec();
    let decoded = ApiRequest::decode(encoded.as_slice()).expect("decode ApiRequest");

    assert_eq!(
        decoded.method_id,
        ApiMethodId::ApiAccountUpdateprofile as i32
    );
    assert_eq!(decoded.params, payload);
}

#[test]
fn user_full_roundtrip_preserves_extended_basic_fields() {
    let full = UserFull {
        kind: Some(user_full::Kind::UserFull(UserFullCtor {
            id: 42,
            about: Some("hello".to_string()),
            settings: Some(PeerSettings {
                kind: Some(peer_settings::Kind::PeerSettings(
                    PeerSettingsCtor::default(),
                )),
            }),
            notify_settings: Some(PeerNotifySettings {
                kind: Some(peer_notify_settings::Kind::PeerNotifySettings(
                    PeerNotifySettingsCtor::default(),
                )),
            }),
            common_chats_count: 0,
            gender: Some("female".to_string()),
            age: Some(23),
            region: Some("CN-Guangdong".to_string()),
            ..Default::default()
        })),
    };

    let encoded = full.encode_to_vec();
    let decoded = UserFull::decode(encoded.as_slice()).expect("decode UserFull");

    match decoded.kind {
        Some(user_full::Kind::UserFull(inner)) => {
            assert_eq!(inner.gender.as_deref(), Some("female"));
            assert_eq!(inner.age, Some(23));
            assert_eq!(inner.region.as_deref(), Some("CN-Guangdong"));
        }
        other => panic!("unexpected user full payload: {:?}", other),
    }
}
