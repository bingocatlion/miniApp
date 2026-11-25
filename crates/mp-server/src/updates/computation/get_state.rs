//! getState 计算逻辑。

use im_protocol::protocol::{updates_state, UpdatesState, UpdatesStateCtor};

use crate::messaging::update_state::UpdateStateSnapshot;
use crate::updates::types::{GetStateContext, UpdatesStateResult};

/// getState 计算输出（状态 + unread_count）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComputedGetState {
    pub state: UpdatesStateResult,
    pub unread_count: i32,
}

/// 构建 getState 上下文。
pub fn build_get_state_context(app_id: i64, user_id: i64, device_id: i64) -> GetStateContext {
    GetStateContext {
        app_id,
        user_id,
        device_id,
    }
}

/// 计算 getState 结果。
///
/// `resolve_unread_count` 由调用方提供（通常来自 repository 回调）。
#[cfg_attr(feature = "otel", tracing::instrument(skip_all))]
pub fn compute_get_state<R>(
    context: GetStateContext,
    snapshot: UpdateStateSnapshot,
    resolve_unread_count: R,
) -> ComputedGetState
where
    R: FnOnce(GetStateContext) -> i32,
{
    let state = UpdatesStateResult {
        pts: snapshot.pts,
        qts: snapshot.qts,
        seq: snapshot.seq,
        date: snapshot.date as i32,
    };
    let unread_count = resolve_unread_count(context);

    tracing::debug!(method = "updates.getState", "computed updates state");

    ComputedGetState {
        state,
        unread_count,
    }
}

/// 将计算结果转换为协议层 `UpdatesState`。
pub fn build_updates_state_from_computed(computed: ComputedGetState) -> UpdatesState {
    UpdatesState {
        kind: Some(updates_state::Kind::UpdatesState(UpdatesStateCtor {
            pts: clamp_i64_to_i32(computed.state.pts),
            qts: clamp_i64_to_i32(computed.state.qts),
            date: computed.state.date,
            seq: clamp_i64_to_i32(computed.state.seq),
            unread_count: computed.unread_count,
            ..Default::default()
        })),
    }
}

fn clamp_i64_to_i32(value: i64) -> i32 {
    if value > i32::MAX as i64 {
        i32::MAX
    } else if value < i32::MIN as i64 {
        i32::MIN
    } else {
        value as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_get_state_reads_snapshot_and_applies_unread_callback() {
        let context = build_get_state_context(9, 42, 7);
        let snapshot = UpdateStateSnapshot {
            pts: 11,
            qts: 3,
            seq: 99,
            date: 1_711_111_111,
        };

        let computed = compute_get_state(context, snapshot, |ctx| {
            assert_eq!(ctx.app_id, 9);
            assert_eq!(ctx.user_id, 42);
            assert_eq!(ctx.device_id, 7);
            5
        });

        assert_eq!(computed.state.pts, 11);
        assert_eq!(computed.state.qts, 3);
        assert_eq!(computed.state.seq, 99);
        assert_eq!(computed.state.date, 1_711_111_111_i32);
        assert_eq!(computed.unread_count, 5);
    }

    #[test]
    fn build_updates_state_from_computed_sets_protocol_fields() {
        let state = build_updates_state_from_computed(ComputedGetState {
            state: UpdatesStateResult {
                pts: 12,
                qts: 8,
                seq: 4,
                date: 333,
            },
            unread_count: 7,
        });

        match state.kind {
            Some(updates_state::Kind::UpdatesState(inner)) => {
                assert_eq!(inner.pts, 12);
                assert_eq!(inner.qts, 8);
                assert_eq!(inner.seq, 4);
                assert_eq!(inner.date, 333);
                assert_eq!(inner.unread_count, 7);
            }
            other => panic!("unexpected updates state kind: {:?}", other),
        }
    }
}
