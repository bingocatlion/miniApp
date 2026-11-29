//! getDifference 计算入口。

use im_protocol::error::ProtocolResult;
use im_protocol::protocol::{UpdatesDifference, UpdatesGetDifferenceRequest};

use crate::updates::computation::{
    build_difference_context, execute_difference_plan_checked, FetchedSliceFields,
};

/// 计算 `updates.getDifference`，由调用方注入切片读取函数。
#[cfg_attr(feature = "otel", tracing::instrument(skip_all))]
pub fn compute_get_difference_with_fetchers<FQ, FP>(
    request: &UpdatesGetDifferenceRequest,
    current_pts: i64,
    current_qts: i64,
    current_date: i64,
    current_seq: i64,
    fetch_qts_slice_fields: FQ,
    fetch_pts_slice_fields: FP,
) -> ProtocolResult<UpdatesDifference>
where
    FQ: FnMut(i64) -> FetchedSliceFields,
    FP: FnMut(i64) -> FetchedSliceFields,
{
    execute_difference_plan_checked(
        request,
        build_difference_context(current_pts, current_qts, current_date, current_seq),
        fetch_qts_slice_fields,
        fetch_pts_slice_fields,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::computation::{
        build_fetched_slice_fields, build_fetched_slice_fields_with_counts,
    };
    use im_protocol::protocol::{
        updates_difference, updates_state, UkUpdate, UpdatesGetDifferenceRequest,
    };

    fn base_request() -> UpdatesGetDifferenceRequest {
        UpdatesGetDifferenceRequest {
            pts: 0,
            pts_total_limit: Some(100),
            qts: 0,
            qts_limit: Some(100),
            date: 100,
            pts_limit: Some(100),
            ..Default::default()
        }
    }

    #[test]
    fn compute_get_difference_with_fetchers_returns_empty_when_already_caught_up() {
        let request = UpdatesGetDifferenceRequest {
            pts: 3,
            ..base_request()
        };

        let difference = compute_get_difference_with_fetchers(
            &request,
            3,
            0,
            100,
            8,
            |_from_qts| build_fetched_slice_fields(None, false, Vec::new()),
            |_from_pts| build_fetched_slice_fields(None, false, Vec::new()),
        )
        .expect("compute difference should succeed");

        assert!(matches!(
            difference.kind,
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(_))
        ));
    }

    #[test]
    fn compute_get_difference_with_fetchers_returns_full_difference_when_within_limit() {
        let request = UpdatesGetDifferenceRequest {
            pts: 1,
            pts_limit: Some(10),
            ..base_request()
        };

        let difference = compute_get_difference_with_fetchers(
            &request,
            3,
            0,
            100,
            8,
            |_from_qts| build_fetched_slice_fields(None, false, Vec::new()),
            |_from_pts| {
                build_fetched_slice_fields(
                    Some(2),
                    false,
                    vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
                )
            },
        )
        .expect("compute difference should succeed");

        assert!(matches!(
            difference.kind,
            Some(updates_difference::Kind::UpdatesDifference(_))
        ));
    }

    #[test]
    fn compute_get_difference_with_fetchers_returns_slice_when_pts_exceeds_limit() {
        let request = UpdatesGetDifferenceRequest {
            pts: 1,
            pts_limit: Some(1),
            ..base_request()
        };

        let difference = compute_get_difference_with_fetchers(
            &request,
            3,
            0,
            100,
            8,
            |_from_qts| build_fetched_slice_fields(None, false, Vec::new()),
            |_from_pts| {
                build_fetched_slice_fields(
                    Some(2),
                    false,
                    vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
                )
            },
        )
        .expect("compute difference should succeed");

        assert!(matches!(
            difference.kind,
            Some(updates_difference::Kind::UpdatesDifferenceSlice(_))
        ));
    }

    #[test]
    fn compute_get_difference_with_fetchers_returns_too_long_when_pts_gap_detected() {
        let request = UpdatesGetDifferenceRequest {
            pts: 1,
            ..base_request()
        };

        let difference = compute_get_difference_with_fetchers(
            &request,
            20,
            0,
            100,
            8,
            |_from_qts| build_fetched_slice_fields(None, false, Vec::new()),
            |_from_pts| build_fetched_slice_fields(Some(10), true, vec![UkUpdate { kind: None }]),
        )
        .expect("compute difference should succeed");

        assert!(matches!(
            difference.kind,
            Some(updates_difference::Kind::UpdatesDifferenceTooLong(_))
        ));
    }

    #[test]
    fn compute_get_difference_with_fetchers_returns_too_long_when_pts_total_limit_exceeded() {
        let request = UpdatesGetDifferenceRequest {
            pts: 1,
            pts_total_limit: Some(1),
            ..base_request()
        };

        let difference = compute_get_difference_with_fetchers(
            &request,
            20,
            0,
            100,
            8,
            |_from_qts| build_fetched_slice_fields(None, false, Vec::new()),
            |_from_pts| {
                build_fetched_slice_fields(
                    Some(2),
                    false,
                    vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
                )
            },
        )
        .expect("compute difference should succeed");

        assert!(matches!(
            difference.kind,
            Some(updates_difference::Kind::UpdatesDifferenceTooLong(_))
        ));
    }

    #[test]
    fn compute_get_difference_with_fetchers_returns_qts_slice_when_qts_limit_exceeded() {
        let request = UpdatesGetDifferenceRequest {
            pts: 20,
            qts: 1,
            qts_limit: Some(1),
            ..base_request()
        };

        let difference = compute_get_difference_with_fetchers(
            &request,
            20,
            10,
            100,
            8,
            |_from_qts| {
                build_fetched_slice_fields(
                    Some(2),
                    false,
                    vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
                )
            },
            |_from_pts| build_fetched_slice_fields(Some(2), false, vec![UkUpdate { kind: None }]),
        )
        .expect("compute difference should succeed");

        match difference.kind {
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                assert_eq!(value.other_updates.len(), 1);
                let state = value
                    .intermediate_state
                    .expect("qts-limited slice should carry intermediate state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(inner)) => {
                        assert_eq!(inner.pts, 20);
                        assert_eq!(inner.qts, 2);
                    }
                    other => panic!("unexpected qts slice state: {:?}", other),
                }
            }
            other => panic!("unexpected difference kind: {:?}", other),
        }
    }

    #[test]
    fn compute_get_difference_with_fetchers_returns_full_when_pts_count_equals_limit() {
        let request = UpdatesGetDifferenceRequest {
            pts: 1,
            pts_limit: Some(2),
            ..base_request()
        };

        let difference = compute_get_difference_with_fetchers(
            &request,
            3,
            0,
            100,
            8,
            |_from_qts| build_fetched_slice_fields(None, false, Vec::new()),
            |_from_pts| {
                build_fetched_slice_fields(
                    Some(2),
                    false,
                    vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
                )
            },
        )
        .expect("compute difference should succeed");

        match difference.kind {
            Some(updates_difference::Kind::UpdatesDifference(inner)) => {
                assert_eq!(inner.other_updates.len(), 2);
                let state = inner.state.expect("full result should carry final state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(state)) => {
                        assert_eq!(state.pts, 3);
                        assert_eq!(state.qts, 0);
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("unexpected kind: {:?}", other),
        }
    }

    #[test]
    fn compute_get_difference_with_fetchers_returns_slice_with_intermediate_state_when_pts_exceeds_limit(
    ) {
        let request = UpdatesGetDifferenceRequest {
            pts: 1,
            pts_limit: Some(1),
            ..base_request()
        };

        let difference = compute_get_difference_with_fetchers(
            &request,
            3,
            0,
            100,
            8,
            |_from_qts| build_fetched_slice_fields(None, false, Vec::new()),
            |_from_pts| {
                build_fetched_slice_fields(
                    Some(2),
                    false,
                    vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
                )
            },
        )
        .expect("compute difference should succeed");

        match difference.kind {
            Some(updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
                assert_eq!(inner.other_updates.len(), 1);
                let state = inner
                    .intermediate_state
                    .expect("slice result should carry intermediate_state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(state)) => {
                        assert_eq!(state.pts, 2);
                        assert_eq!(state.qts, 0);
                        assert_eq!(state.seq, 8);
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("unexpected kind: {:?}", other),
        }
    }

    #[test]
    fn compute_get_difference_uses_pts_count_for_limit_and_intermediate_state() {
        let request = UpdatesGetDifferenceRequest {
            pts: 1,
            pts_limit: Some(2),
            ..base_request()
        };

        let difference = compute_get_difference_with_fetchers(
            &request,
            6,
            0,
            100,
            8,
            |_from_qts| build_fetched_slice_fields(None, false, Vec::new()),
            |_from_pts| {
                build_fetched_slice_fields_with_counts(
                    Some(4),
                    false,
                    vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
                    vec![3, 2],
                )
            },
        )
        .expect("compute difference should succeed");

        match difference.kind {
            Some(updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
                assert_eq!(inner.other_updates.len(), 1);
                let state = inner
                    .intermediate_state
                    .expect("slice result should carry intermediate_state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(state)) => {
                        assert_eq!(state.pts, 4);
                        assert_eq!(state.qts, 0);
                        assert_eq!(state.seq, 8);
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("unexpected kind: {:?}", other),
        }
    }

    #[test]
    fn compute_get_difference_uses_qts_count_for_limit_and_intermediate_state() {
        let request = UpdatesGetDifferenceRequest {
            pts: 5,
            qts: 1,
            qts_limit: Some(3),
            ..base_request()
        };

        let difference = compute_get_difference_with_fetchers(
            &request,
            5,
            6,
            100,
            8,
            |_from_qts| {
                build_fetched_slice_fields_with_counts(
                    Some(4),
                    false,
                    vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
                    vec![3, 2],
                )
            },
            |_from_pts| build_fetched_slice_fields(None, false, Vec::new()),
        )
        .expect("compute difference should succeed");

        match difference.kind {
            Some(updates_difference::Kind::UpdatesDifferenceSlice(inner)) => {
                assert_eq!(inner.other_updates.len(), 1);
                let state = inner
                    .intermediate_state
                    .expect("slice result should carry intermediate_state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(state)) => {
                        assert_eq!(state.pts, 5);
                        assert_eq!(state.qts, 4);
                        assert_eq!(state.seq, 8);
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("unexpected kind: {:?}", other),
        }
    }

    #[test]
    fn compute_get_difference_with_fetchers_returns_empty_when_fetchers_return_empty_updates() {
        let request = UpdatesGetDifferenceRequest {
            pts: 10,
            qts: 5,
            ..base_request()
        };

        let difference = compute_get_difference_with_fetchers(
            &request,
            10,
            5,
            100,
            8,
            |_from_qts| build_fetched_slice_fields(None, false, Vec::new()),
            |_from_pts| build_fetched_slice_fields(None, false, Vec::new()),
        )
        .expect("compute difference should succeed");

        assert!(matches!(
            difference.kind,
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(_))
        ));
    }
}
