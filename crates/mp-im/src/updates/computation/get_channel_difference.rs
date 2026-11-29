//! getChannelDifference 计算入口。

use im_protocol::error::ProtocolResult;
use im_protocol::protocol::UpdatesChannelDifference;

use crate::updates::computation::{
    build_channel_difference_context, execute_channel_difference_plan_checked, FetchedSliceFields,
};

/// 计算 `updates.getChannelDifference`，由调用方注入切片读取函数。
#[cfg_attr(
    feature = "otel",
    tracing::instrument(skip_all, fields(app_id, channel_id))
)]
pub fn compute_get_channel_difference_with_fetcher<F>(
    app_id: i64,
    channel_id: i64,
    requested_pts: i64,
    current_pts: i64,
    limit: i32,
    fetch_channel_slice_fields: F,
) -> ProtocolResult<UpdatesChannelDifference>
where
    F: FnMut(i64) -> FetchedSliceFields,
{
    execute_channel_difference_plan_checked(
        build_channel_difference_context(app_id, channel_id, requested_pts, current_pts, limit),
        fetch_channel_slice_fields,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::computation::build_fetched_slice_fields;
    use im_protocol::protocol::{updates_channel_difference, UkUpdate};

    #[test]
    fn compute_get_channel_difference_with_fetcher_returns_empty_when_caught_up() {
        let difference =
            compute_get_channel_difference_with_fetcher(9, 777, 10, 10, 100, |_from_pts| {
                build_fetched_slice_fields(None, false, Vec::new())
            })
            .expect("channel difference should succeed");

        match difference.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifferenceEmpty(inner)) => {
                assert_eq!(inner.r#final, Some(true));
                assert_eq!(inner.timeout, Some(1));
            }
            other => panic!("unexpected kind: {:?}", other),
        }
    }

    #[test]
    fn compute_get_channel_difference_with_fetcher_returns_full_difference_when_within_limit() {
        let difference =
            compute_get_channel_difference_with_fetcher(9, 777, 1, 3, 100, |_from_pts| {
                build_fetched_slice_fields(
                    Some(2),
                    false,
                    vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
                )
            })
            .expect("channel difference should succeed");

        match difference.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(inner)) => {
                assert_eq!(inner.r#final, Some(true));
                assert_eq!(inner.timeout, Some(1));
                assert_eq!(inner.pts, 3);
            }
            other => panic!("unexpected kind: {:?}", other),
        }
    }

    #[test]
    fn compute_get_channel_difference_with_fetcher_returns_slice_when_exceeds_limit() {
        let difference =
            compute_get_channel_difference_with_fetcher(9, 777, 1, 3, 1, |_from_pts| {
                build_fetched_slice_fields(
                    Some(2),
                    false,
                    vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
                )
            })
            .expect("channel difference should succeed");

        let updates_channel_difference::Kind::UpdatesChannelDifference(inner) =
            difference.kind.expect("difference kind should exist")
        else {
            panic!("unexpected kind");
        };
        assert_eq!(inner.r#final, Some(false));
        assert_eq!(inner.timeout, None);
        assert_eq!(inner.pts, 2);
        assert_eq!(inner.other_updates.len(), 1);
    }

    #[test]
    fn compute_get_channel_difference_with_fetcher_returns_too_long_when_gap_detected() {
        let difference =
            compute_get_channel_difference_with_fetcher(9, 777, 1, 20, 100, |_from_pts| {
                build_fetched_slice_fields(Some(10), true, vec![UkUpdate { kind: None }])
            })
            .expect("channel difference should succeed");

        let updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(inner) =
            difference.kind.expect("difference kind should exist")
        else {
            panic!("unexpected kind");
        };
        assert_eq!(inner.r#final, Some(true));
        assert_eq!(inner.timeout, Some(1));
    }
}
