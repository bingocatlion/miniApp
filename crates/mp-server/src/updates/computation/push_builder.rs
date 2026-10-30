//! Updates 推送协议包构建。

use im_protocol::protocol::{
    uk_updates, UkUpdate, UkUpdates, UpdateShortCtor, UpdatesCombinedCtor, UpdatesCtor,
};

/// 构建 `updates` 协议包（批量更新，单一 `seq`）。
pub fn build_updates_packet(updates: Vec<UkUpdate>, date: i64, seq: i64) -> UkUpdates {
    UkUpdates {
        kind: Some(uk_updates::Kind::Updates(UpdatesCtor {
            updates,
            users: Vec::new(),
            chats: Vec::new(),
            date: clamp_i64_to_i32(date),
            seq: clamp_i64_to_i32(seq),
        })),
    }
}

/// 构建 `updatesCombined` 协议包（批量更新，包含 `seq_start/seq` 区间）。
pub fn build_updates_combined_packet(
    updates: Vec<UkUpdate>,
    date: i64,
    seq_start: i64,
    seq: i64,
) -> UkUpdates {
    UkUpdates {
        kind: Some(uk_updates::Kind::UpdatesCombined(UpdatesCombinedCtor {
            updates,
            users: Vec::new(),
            chats: Vec::new(),
            date: clamp_i64_to_i32(date),
            seq_start: clamp_i64_to_i32(seq_start),
            seq: clamp_i64_to_i32(seq),
        })),
    }
}

/// 构建 `updateShort` 协议包（单条实时更新）。
pub fn build_update_short_packet(update: UkUpdate, date: i64) -> UkUpdates {
    UkUpdates {
        kind: Some(uk_updates::Kind::UpdateShort(UpdateShortCtor {
            update: Some(update),
            date: clamp_i64_to_i32(date),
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
    fn build_updates_packet_builds_updates_ctor() {
        let packet = build_updates_packet(vec![UkUpdate { kind: None }], 123, 9);
        match packet.kind {
            Some(uk_updates::Kind::Updates(inner)) => {
                assert_eq!(inner.updates.len(), 1);
                assert_eq!(inner.date, 123);
                assert_eq!(inner.seq, 9);
            }
            other => panic!("unexpected kind: {:?}", other),
        }
    }

    #[test]
    fn build_updates_combined_packet_builds_updates_combined_ctor() {
        let packet = build_updates_combined_packet(vec![UkUpdate { kind: None }], 123, 7, 9);
        match packet.kind {
            Some(uk_updates::Kind::UpdatesCombined(inner)) => {
                assert_eq!(inner.updates.len(), 1);
                assert_eq!(inner.date, 123);
                assert_eq!(inner.seq_start, 7);
                assert_eq!(inner.seq, 9);
            }
            other => panic!("unexpected kind: {:?}", other),
        }
    }

    #[test]
    fn build_update_short_packet_builds_update_short_ctor() {
        let packet = build_update_short_packet(UkUpdate { kind: None }, 456);
        match packet.kind {
            Some(uk_updates::Kind::UpdateShort(inner)) => {
                assert!(inner.update.is_some());
                assert_eq!(inner.date, 456);
            }
            other => panic!("unexpected kind: {:?}", other),
        }
    }

    #[test]
    fn push_builder_clamps_large_values_to_i32() {
        let updates = build_updates_packet(vec![UkUpdate { kind: None }], i64::MAX, i64::MAX);
        match updates.kind {
            Some(uk_updates::Kind::Updates(inner)) => {
                assert_eq!(inner.date, i32::MAX);
                assert_eq!(inner.seq, i32::MAX);
            }
            other => panic!("unexpected kind: {:?}", other),
        }

        let combined = build_updates_combined_packet(
            vec![UkUpdate { kind: None }],
            i64::MAX,
            i64::MAX,
            i64::MAX,
        );
        match combined.kind {
            Some(uk_updates::Kind::UpdatesCombined(inner)) => {
                assert_eq!(inner.date, i32::MAX);
                assert_eq!(inner.seq_start, i32::MAX);
                assert_eq!(inner.seq, i32::MAX);
            }
            other => panic!("unexpected kind: {:?}", other),
        }
    }
}
