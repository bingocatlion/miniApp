#![cfg(feature = "server")]

use std::cell::Cell;

use im_protocol::protocol::{
    updates_difference, ApiMethodId, SyncState, UpdatesGetDifferenceRequest,
    UpdatesGetDifferenceResponse,
};
use im_protocol::{ProtocolError, RpcContext};
use mp_im::updates::{
    computation::build_updates_difference_empty, rpc::get_difference, types::GetStateContext,
};
use prost::Message;

/// The wire dispatcher uses the authenticated scope and refuses an unnegotiated envelope cursor.
#[test]
fn should_route_account_difference_using_verified_connection_scope() {
    let context = RpcContext::builder()
        .connection_id("updates-rpc-contract".into())
        .session_id(11)
        .user_id(Some(12))
        .app_id(Some(13))
        .device_id(14)
        .request_id(15)
        .method_id(ApiMethodId::ApiUpdatesGetdifference as i32)
        .build();
    let observations = Cell::new(0);
    let mut request = UpdatesGetDifferenceRequest {
        pts: 21,
        ..Default::default()
    };

    let bytes = get_difference(
        &context,
        &request.encode_to_vec(),
        || panic!("the authenticated application should take precedence"),
        |scope, request| {
            assert_eq!(
                scope,
                GetStateContext {
                    app_id: 13,
                    user_id: 12,
                    device_id: 14
                }
            );
            assert_eq!(request.pts, 21);
            Ok(build_updates_difference_empty(22, 23))
        },
        |_, _| panic!("a compatibility request should only use the legacy reader"),
        || observations.set(observations.get() + 1),
    )
    .unwrap();
    let response = UpdatesGetDifferenceResponse::decode(bytes.as_slice()).unwrap();
    let Some(updates_difference::Kind::UpdatesDifferenceEmpty(empty)) =
        response.result.and_then(|result| result.kind)
    else {
        panic!("expected an empty legacy difference");
    };
    assert_eq!((empty.date, empty.seq), (22, 23));
    assert!(response.sync_state.is_none());

    request.from_state = Some(SyncState {
        pts: 1_i64 << 32,
        ..Default::default()
    });
    let error = get_difference(
        &context,
        &request.encode_to_vec(),
        || panic!("the authenticated application should take precedence"),
        |_, _| panic!("an envelope cursor should never reach the legacy reader"),
        |_, _| panic!("envelope v2 has not been negotiated"),
        || observations.set(observations.get() + 1),
    )
    .unwrap_err();
    assert!(
        matches!(error, ProtocolError::RpcError { code: 501, ref message }
        if message == "IM_ENVELOPE_DIFFERENCE_V2_NOT_IMPLEMENTED")
    );
    assert_eq!(observations.get(), 2);
}
