//! 超级群成员数缓存（内存 TTL）。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::RwLock;

const DEFAULT_MEMBER_COUNT_TTL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SupergroupKey {
    app_id: i64,
    supergroup_id: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CacheEntry {
    member_count: i64,
    expire_at: Instant,
}

/// 超级群成员数缓存。
#[derive(Debug, Clone)]
pub struct SupergroupMemberCountCache {
    ttl: Duration,
    entries: Arc<RwLock<HashMap<SupergroupKey, CacheEntry>>>,
}

impl Default for SupergroupMemberCountCache {
    fn default() -> Self {
        Self::new(DEFAULT_MEMBER_COUNT_TTL)
    }
}

impl SupergroupMemberCountCache {
    /// 使用指定 TTL 构建缓存。
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// 写入超级群成员数缓存。
    pub fn set_member_count(&self, app_id: i64, supergroup_id: i64, member_count: i64) {
        let key = SupergroupKey {
            app_id,
            supergroup_id,
        };
        self.entries.write().insert(
            key,
            CacheEntry {
                member_count,
                expire_at: Instant::now() + self.ttl,
            },
        );
    }

    /// 读取超级群成员数缓存（过期自动失效）。
    pub fn get_member_count(&self, app_id: i64, supergroup_id: i64) -> Option<i64> {
        let key = SupergroupKey {
            app_id,
            supergroup_id,
        };
        let now = Instant::now();
        {
            let entries = self.entries.read();
            let entry = entries.get(&key)?;
            if entry.expire_at > now {
                return Some(entry.member_count);
            }
        }
        self.entries.write().remove(&key);
        None
    }

    /// 成员变化事件触发缓存失效。
    pub fn invalidate_on_member_changed(&self, app_id: i64, supergroup_id: i64) {
        let key = SupergroupKey {
            app_id,
            supergroup_id,
        };
        self.entries.write().remove(&key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::backends::memory::{MemoryChannelMessageStore, MemoryPtsCounter};
    use crate::updates::write::channel_writer::{ChannelWriter, SupergroupDispatchMode};
    use std::thread;

    #[test]
    fn member_count_cache_returns_value_before_ttl_expires() {
        let cache = SupergroupMemberCountCache::new(Duration::from_millis(100));
        cache.set_member_count(9, 7001, 1234);
        assert_eq!(cache.get_member_count(9, 7001), Some(1234));
    }

    #[test]
    fn member_count_cache_expires_entries() {
        let cache = SupergroupMemberCountCache::new(Duration::from_millis(20));
        cache.set_member_count(9, 7001, 1234);
        thread::sleep(Duration::from_millis(30));
        assert_eq!(cache.get_member_count(9, 7001), None);
    }

    #[test]
    fn member_count_cache_invalidates_on_member_changed_event() {
        let cache = SupergroupMemberCountCache::default();
        cache.set_member_count(9, 7001, 1234);
        cache.invalidate_on_member_changed(9, 7001);
        assert_eq!(cache.get_member_count(9, 7001), None);
    }

    #[test]
    fn member_count_cache_is_scoped_by_app_and_supergroup() {
        let cache = SupergroupMemberCountCache::default();
        cache.set_member_count(9, 7001, 111);
        cache.set_member_count(10, 7001, 222);
        cache.set_member_count(9, 7002, 333);

        assert_eq!(cache.get_member_count(9, 7001), Some(111));
        assert_eq!(cache.get_member_count(10, 7001), Some(222));
        assert_eq!(cache.get_member_count(9, 7002), Some(333));
    }

    #[test]
    fn member_count_cache_drives_supergroup_mode_switch_bidirectionally() {
        let cache = SupergroupMemberCountCache::default();
        let app_id = 9;
        let supergroup_id = 7001;

        cache.set_member_count(app_id, supergroup_id, 1999);
        let previous_count = cache
            .get_member_count(app_id, supergroup_id)
            .expect("missing previous member count");
        assert_eq!(
            ChannelWriter::<MemoryPtsCounter, MemoryChannelMessageStore>::select_supergroup_dispatch_mode(
                previous_count as usize
            ),
            SupergroupDispatchMode::Realtime
        );

        cache.invalidate_on_member_changed(app_id, supergroup_id);
        assert_eq!(cache.get_member_count(app_id, supergroup_id), None);

        cache.set_member_count(app_id, supergroup_id, 2000);
        let up_count = cache
            .get_member_count(app_id, supergroup_id)
            .expect("missing up-switch member count");
        let up_switch =
            ChannelWriter::<MemoryPtsCounter, MemoryChannelMessageStore>::resolve_supergroup_mode_switch(
                previous_count as usize,
                up_count as usize,
            );
        assert!(up_switch.crossed_threshold);
        assert_eq!(up_switch.previous_mode, SupergroupDispatchMode::Realtime);
        assert_eq!(up_switch.current_mode, SupergroupDispatchMode::Channel);
        assert!(!up_switch.migrate_history);

        cache.invalidate_on_member_changed(app_id, supergroup_id);
        cache.set_member_count(app_id, supergroup_id, 1800);
        let down_count = cache
            .get_member_count(app_id, supergroup_id)
            .expect("missing down-switch member count");
        let down_switch =
            ChannelWriter::<MemoryPtsCounter, MemoryChannelMessageStore>::resolve_supergroup_mode_switch(
                up_count as usize,
                down_count as usize,
            );
        assert!(down_switch.crossed_threshold);
        assert_eq!(down_switch.previous_mode, SupergroupDispatchMode::Channel);
        assert_eq!(down_switch.current_mode, SupergroupDispatchMode::Realtime);
        assert!(!down_switch.migrate_history);
    }
}
