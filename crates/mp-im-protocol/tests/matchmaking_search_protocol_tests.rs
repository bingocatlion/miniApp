use mp_im_protocol::protocol::{
    ApiInvokeModeValue, ApiMethodId, ApiRequest, MatchmakingSearchRequest, MatchmakingSortValue,
    MatchmakingStatusValue,
};
use prost::Message;

#[test]
fn matchmaking_method_ids_are_stable() {
    assert_eq!(ApiMethodId::ApiMatchmakingCreate as i32, 500);
    assert_eq!(ApiMethodId::ApiMatchmakingJoin as i32, 501);
    assert_eq!(ApiMethodId::ApiMatchmakingLeave as i32, 502);
    assert_eq!(ApiMethodId::ApiMatchmakingFinish as i32, 503);
    assert_eq!(ApiMethodId::ApiMatchmakingCancel as i32, 504);
    assert_eq!(ApiMethodId::ApiMatchmakingGet as i32, 505);
    assert_eq!(ApiMethodId::ApiMatchmakingSearch as i32, 506);
}

#[test]
fn matchmaking_search_request_roundtrip_preserves_sort_and_preferred_creators() {
    let request = MatchmakingSearchRequest {
        game: Some("valorant".to_string()),
        mode: Some("5v5".to_string()),
        status: Some(MatchmakingStatusValue::MatchmakingStatusWaiting as i32),
        creator_id: Some(1001),
        start_time_after: Some(1_735_689_600),
        start_time_before: Some(1_735_776_000),
        has_open_seats: Some(true),
        page: Some(1),
        page_size: Some(20),
        sort: Some(MatchmakingSortValue::MatchmakingSortRecommended as i32),
        preferred_creator_ids: vec![1001, 2002, 3003],
    };

    let encoded = MatchmakingSearchRequest::encode_to_vec(&request);
    let decoded = MatchmakingSearchRequest::decode(&encoded[..]).expect("decode should succeed");

    assert_eq!(decoded.game.as_deref(), Some("valorant"));
    assert_eq!(decoded.mode.as_deref(), Some("5v5"));
    assert_eq!(
        decoded.status,
        Some(MatchmakingStatusValue::MatchmakingStatusWaiting as i32)
    );
    assert_eq!(
        decoded.sort,
        Some(MatchmakingSortValue::MatchmakingSortRecommended as i32)
    );
    assert_eq!(decoded.preferred_creator_ids, vec![1001, 2002, 3003]);
}

#[test]
fn api_request_roundtrip_preserves_matchmaking_search_payload() {
    let search = MatchmakingSearchRequest {
        game: Some("apex".to_string()),
        mode: Some("ranked".to_string()),
        status: Some(MatchmakingStatusValue::MatchmakingStatusWaiting as i32),
        creator_id: None,
        start_time_after: None,
        start_time_before: None,
        has_open_seats: Some(true),
        page: Some(2),
        page_size: Some(10),
        sort: Some(MatchmakingSortValue::MatchmakingSortStartTime as i32),
        preferred_creator_ids: vec![42, 84],
    };

    let request = ApiRequest {
        request_id: 9001,
        method: "matchmaking.search".to_string(),
        method_id: ApiMethodId::ApiMatchmakingSearch as i32,
        params: search.encode_to_vec(),
        request_time: 1_735_689_600,
        timeout: 30,
        app_id: 0,
        invoke_mode: ApiInvokeModeValue::ApiInvokeModeDefault as i32,
        invoke_layer: 0,
        invoke_scope: None,
    };

    let wire = ApiRequest::encode_to_vec(&request);
    let decoded_request = ApiRequest::decode(&wire[..]).expect("api decode should succeed");
    assert_eq!(
        decoded_request.method_id,
        ApiMethodId::ApiMatchmakingSearch as i32
    );

    let decoded_search = MatchmakingSearchRequest::decode(decoded_request.params.as_slice())
        .expect("search payload decode should succeed");
    assert_eq!(decoded_search.game.as_deref(), Some("apex"));
    assert_eq!(decoded_search.mode.as_deref(), Some("ranked"));
    assert_eq!(
        decoded_search.sort,
        Some(MatchmakingSortValue::MatchmakingSortStartTime as i32)
    );
    assert_eq!(decoded_search.preferred_creator_ids, vec![42, 84]);
}
