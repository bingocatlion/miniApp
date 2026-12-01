//! In-memory Updates state and legacy routing cursors.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};

use im_protocol::protocol::UkUpdate;

pub use crate::updates::types::UpdateStateSnapshot;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelStateSnapshot {
    pub pts: i64,
    pub date: i64,
}

#[derive(Debug, Clone, Copy, Default)]
struct UpdateState {
    pts: i64,
    seq: i64,
    qts: i64,
    date: i64,
}

#[derive(Debug, Clone, Copy, Default)]
struct ChannelState {
    pts: i64,
    date: i64,
}

#[derive(Debug, Clone)]
struct StoredUpdate {
    pts: i64,
    update: UkUpdate,
}

#[derive(Debug, Clone)]
struct StoredQtsUpdate {
    qts: i64,
    update: UkUpdate,
}

type QtsScopeKey = (i64, i64, i64);
type AccountScopeKey = (i64, i64);
type ChannelScopeKey = (i64, i64);

fn qts_scope_candidates(app_id: i64, user_id: i64, device_id: i64) -> Vec<QtsScopeKey> {
    let mut candidates = vec![(app_id, user_id, device_id)];
    if device_id != 0 {
        candidates.push((app_id, user_id, 0));
    }
    if app_id != 0 {
        candidates.push((0, user_id, device_id));
        if device_id != 0 {
            candidates.push((0, user_id, 0));
        }
    }
    candidates
}

#[derive(Debug, Default, Clone)]
pub struct UpdateSlice {
    pub updates: Vec<UkUpdate>,
    pub earliest_pts: Option<i64>,
    pub has_gap: bool,
}

/// In-memory updates state manager.
///
/// NOTE: This is a baseline implementation to support PTS/SEQ allocation.
/// Persistent storage should be wired through RepositoryManager later.
#[derive(Clone)]
pub struct UpdateStateManager {
    default_app_id: Arc<dyn Fn() -> i64 + Send + Sync>,
    inner: Arc<RwLock<HashMap<AccountScopeKey, UpdateState>>>,
    updates: Arc<RwLock<HashMap<AccountScopeKey, VecDeque<StoredUpdate>>>>,
    qts_state: Arc<RwLock<HashMap<QtsScopeKey, i64>>>,
    qts_updates: Arc<RwLock<HashMap<QtsScopeKey, VecDeque<StoredQtsUpdate>>>>,
    channel_states: Arc<RwLock<HashMap<ChannelScopeKey, ChannelState>>>,
    channel_updates: Arc<RwLock<HashMap<ChannelScopeKey, VecDeque<StoredUpdate>>>>,
}

impl UpdateStateManager {
    /// Creates in-memory state for the standard legacy application ID.
    pub fn new() -> Self {
        Self::with_default_app_id(|| 1)
    }

    /// Creates state with a resolver for the host's positive default application ID.
    ///
    /// ```
    /// use mp_im::routing::update_state::UpdateStateManager;
    ///
    /// let configured_app_id = 42;
    /// let state = UpdateStateManager::with_default_app_id(move || configured_app_id);
    /// let first = state.next_channel_state(7);
    /// assert_eq!(state.get_channel_state_for_app(42, 7), Some(first));
    /// ```
    pub fn with_default_app_id(default_app_id: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        Self {
            default_app_id: Arc::new(default_app_id),
            inner: Arc::new(RwLock::new(HashMap::new())),
            updates: Arc::new(RwLock::new(HashMap::new())),
            qts_state: Arc::new(RwLock::new(HashMap::new())),
            qts_updates: Arc::new(RwLock::new(HashMap::new())),
            channel_states: Arc::new(RwLock::new(HashMap::new())),
            channel_updates: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Allocates account state in the configured default application.
    pub fn next_state_for_user(&self, user_id: i64) -> UpdateStateSnapshot {
        self.next_state_for_app_user((self.default_app_id)(), user_id)
    }

    /// Allocates an independent PTS and SEQ for this application and account.
    pub fn next_state_for_app_user(&self, app_id: i64, user_id: i64) -> UpdateStateSnapshot {
        self.next_state_for_app_user_with_pts_count(app_id, user_id, 1)
    }

    /// Advances one outgoing account event by its covered number of PTS positions.
    pub fn next_state_for_app_user_with_pts_count(
        &self,
        app_id: i64,
        user_id: i64,
        count: i32,
    ) -> UpdateStateSnapshot {
        let key = (self.normalize_app_id(app_id), user_id);
        let mut guard = self.inner.write();
        let state = match guard.entry(key) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let loaded = self.load_state_from_store(key);
                entry.insert(loaded.unwrap_or_default())
            }
        };

        state.pts = state.pts.saturating_add(i64::from(count.max(1)));
        state.seq = state.seq.saturating_add(1);
        state.date = current_timestamp_secs();

        let snapshot = UpdateStateSnapshot {
            pts: state.pts,
            seq: state.seq,
            qts: state.qts,
            date: state.date,
        };

        self.persist_state(key, snapshot);
        snapshot
    }

    #[allow(dead_code)]
    pub fn next_qts_for_user(&self, user_id: i64) -> UpdateStateSnapshot {
        self.next_qts_for_app_user_device((self.default_app_id)(), user_id, 0)
    }

    pub fn next_qts_for_app_user(&self, app_id: i64, user_id: i64) -> UpdateStateSnapshot {
        self.next_qts_for_app_user_device(app_id, user_id, 0)
    }

    pub fn next_qts_for_app_user_device(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
    ) -> UpdateStateSnapshot {
        let key = (app_id, user_id, device_id);
        let qts = {
            let mut qts_guard = self.qts_state.write();
            let value = qts_guard.entry(key).or_insert(0);
            *value = value.saturating_add(1);
            *value
        };

        let account_key = (self.normalize_app_id(app_id), user_id);
        let mut guard = self.inner.write();
        let state = match guard.entry(account_key) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let loaded = self.load_state_from_store(account_key);
                entry.insert(loaded.unwrap_or_default())
            }
        };

        state.date = current_timestamp_secs();

        let snapshot = UpdateStateSnapshot {
            pts: state.pts,
            seq: state.seq,
            qts,
            date: state.date,
        };

        self.persist_state(account_key, snapshot);
        snapshot
    }

    pub fn get_state(&self, user_id: i64) -> Option<UpdateStateSnapshot> {
        self.get_state_for_app_user_device((self.default_app_id)(), user_id, 0)
    }

    pub fn get_state_for_app_user(&self, app_id: i64, user_id: i64) -> Option<UpdateStateSnapshot> {
        self.get_state_for_app_user_device(app_id, user_id, 0)
    }

    pub fn get_state_for_app_user_device(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
    ) -> Option<UpdateStateSnapshot> {
        let key = (self.normalize_app_id(app_id), user_id);
        let cached = self.inner.read().get(&key).copied();
        let qts = self.read_qts_with_legacy_fallback(app_id, user_id, device_id);
        let state = cached
            .or_else(|| self.load_state_from_store(key))
            .or_else(|| qts.map(|_| UpdateState::default()))?;
        Some(UpdateStateSnapshot {
            pts: state.pts,
            seq: state.seq,
            qts: qts.unwrap_or(0),
            date: state.date,
        })
    }

    /// 将跨节点消费到的 PTS/SEQ 写入单调收敛到本节点状态。
    ///
    /// 该方法用于 MQ/事件总线消费者：事件携带的 PTS/SEQ 已由写入节点分配，
    /// 消费节点只允许前进本地 getState 可见状态，不能为重复或乱序事件回退状态。
    pub fn advance_state_for_user(&self, user_id: i64, pts: i64, seq: i64) -> UpdateStateSnapshot {
        self.advance_state_for_app_user((self.default_app_id)(), user_id, pts, seq)
    }

    /// Applies an already allocated PTS and SEQ monotonically in their own application.
    pub fn advance_state_for_app_user(
        &self,
        app_id: i64,
        user_id: i64,
        pts: i64,
        seq: i64,
    ) -> UpdateStateSnapshot {
        let key = (self.normalize_app_id(app_id), user_id);
        let mut guard = self.inner.write();
        let state = match guard.entry(key) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let loaded = self.load_state_from_store(key);
                entry.insert(loaded.unwrap_or_default())
            }
        };

        state.pts = state.pts.max(pts);
        state.seq = state.seq.max(seq);
        state.date = current_timestamp_secs();

        let snapshot = UpdateStateSnapshot {
            pts: state.pts,
            seq: state.seq,
            qts: state.qts,
            date: state.date,
        };

        self.persist_state(key, snapshot);
        snapshot
    }

    pub fn next_channel_state(&self, channel_id: i64) -> ChannelStateSnapshot {
        self.next_channel_state_for_app((self.default_app_id)(), channel_id)
    }

    pub fn next_channel_state_for_app(&self, app_id: i64, channel_id: i64) -> ChannelStateSnapshot {
        self.update_channel_state_for_app(app_id, channel_id, |current| current.saturating_add(1))
    }

    /// Changes one channel head using its application-scoped state key.
    fn update_channel_state_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        update_pts: impl FnOnce(i64) -> i64,
    ) -> ChannelStateSnapshot {
        let key = (self.normalize_app_id(app_id), channel_id);
        let mut guard = self.channel_states.write();
        let state = match guard.entry(key) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let loaded = self.load_channel_state_from_store(key);
                entry.insert(loaded.unwrap_or_default())
            }
        };

        state.pts = update_pts(state.pts);
        state.date = current_timestamp_secs();

        let snapshot = ChannelStateSnapshot {
            pts: state.pts,
            date: state.date,
        };

        self.persist_channel_state(key, snapshot);
        snapshot
    }

    #[allow(dead_code)]
    pub fn get_channel_state(&self, channel_id: i64) -> Option<ChannelStateSnapshot> {
        self.get_channel_state_for_app((self.default_app_id)(), channel_id)
    }

    pub fn get_channel_state_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
    ) -> Option<ChannelStateSnapshot> {
        let app_id = self.normalize_app_id(app_id);
        let guard = self.channel_states.read();
        if let Some(state) = guard.get(&(app_id, channel_id)) {
            return Some(ChannelStateSnapshot {
                pts: state.pts,
                date: state.date,
            });
        }

        drop(guard);
        self.load_channel_state_from_store((app_id, channel_id))
            .map(|state| ChannelStateSnapshot {
                pts: state.pts,
                date: state.date,
            })
    }

    /// Adds a PTS update to the configured default application's account queue.
    pub fn record_update(&self, user_id: i64, pts: i64, update: UkUpdate) {
        self.record_update_for_app_user((self.default_app_id)(), user_id, pts, update)
    }

    /// Adds a PTS update to this application's account queue.
    pub fn record_update_for_app_user(
        &self,
        app_id: i64,
        user_id: i64,
        pts: i64,
        update: UkUpdate,
    ) {
        const MAX_UPDATES_PER_USER: usize = 1024;

        let key = (self.normalize_app_id(app_id), user_id);
        let mut guard = self.updates.write();
        let queue = guard.entry(key).or_default();
        queue.push_back(StoredUpdate { pts, update });
        while queue.len() > MAX_UPDATES_PER_USER {
            queue.pop_front();
        }
    }

    pub fn record_qts_update(&self, user_id: i64, qts: i64, update: UkUpdate) {
        let app_id = (self.default_app_id)();
        self.record_qts_update_for_app_device(app_id, user_id, 0, qts, update)
    }

    pub fn record_qts_update_for_app(&self, app_id: i64, user_id: i64, qts: i64, update: UkUpdate) {
        self.record_qts_update_for_app_device(app_id, user_id, 0, qts, update)
    }

    pub fn record_qts_update_for_app_device(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        qts: i64,
        update: UkUpdate,
    ) {
        const MAX_UPDATES_PER_USER: usize = 1024;

        let mut guard = self.qts_updates.write();
        let queue = guard.entry((app_id, user_id, device_id)).or_default();
        queue.push_back(StoredQtsUpdate { qts, update });
        while queue.len() > MAX_UPDATES_PER_USER {
            queue.pop_front();
        }
    }

    /// Records a consumed device event before advancing its local QTS watermark.
    pub fn apply_qts_update_for_app_device(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        qts: i64,
        update: UkUpdate,
    ) {
        self.record_qts_update_for_app_device(app_id, user_id, device_id, qts, update);
        if qts > 0 {
            let mut heads = self.qts_state.write();
            let head = heads.entry((app_id, user_id, device_id)).or_default();
            *head = (*head).max(qts);
        }
    }

    pub fn record_channel_update(&self, channel_id: i64, pts: i64, update: UkUpdate) {
        self.record_channel_update_for_app((self.default_app_id)(), channel_id, pts, update)
    }

    pub fn record_channel_update_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        pts: i64,
        update: UkUpdate,
    ) {
        const MAX_UPDATES_PER_CHANNEL: usize = 1024;

        let app_id = self.normalize_app_id(app_id);
        let mut guard = self.channel_updates.write();
        let queue = guard.entry((app_id, channel_id)).or_default();
        queue.push_back(StoredUpdate { pts, update });
        while queue.len() > MAX_UPDATES_PER_CHANNEL {
            queue.pop_front();
        }
    }

    /// Makes an already allocated update visible before advancing its host's channel head.
    pub fn apply_channel_update_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        pts: i64,
        update: UkUpdate,
    ) {
        self.record_channel_update_for_app(app_id, channel_id, pts, update);
        if pts > 0 {
            self.update_channel_state_for_app(app_id, channel_id, |current| current.max(pts));
        }
    }

    /// Reads the configured default application's PTS queue.
    pub fn updates_since(&self, user_id: i64, from_pts: i64) -> UpdateSlice {
        self.updates_since_for_app_user((self.default_app_id)(), user_id, from_pts)
    }

    /// Reads the contiguous PTS slice for this host and account.
    pub fn updates_since_for_app_user(
        &self,
        app_id: i64,
        user_id: i64,
        from_pts: i64,
    ) -> UpdateSlice {
        let key = (self.normalize_app_id(app_id), user_id);
        let guard = self.updates.read();
        let queue = match guard.get(&key) {
            Some(queue) => queue,
            None => {
                return UpdateSlice {
                    updates: Vec::new(),
                    earliest_pts: None,
                    has_gap: false,
                }
            }
        };

        let earliest_pts = queue.front().map(|item| item.pts);
        let mut expected_pts = from_pts.saturating_add(1);
        let mut has_gap = false;
        let mut updates = Vec::new();
        for item in queue.iter().filter(|item| item.pts > from_pts) {
            if item.pts < expected_pts {
                continue;
            }
            if item.pts > expected_pts {
                has_gap = true;
                break;
            }
            updates.push(item.update.clone());
            expected_pts = expected_pts.saturating_add(1);
        }

        UpdateSlice {
            updates,
            earliest_pts,
            has_gap,
        }
    }

    pub fn channel_updates_since(&self, channel_id: i64, from_pts: i64) -> UpdateSlice {
        self.channel_updates_since_for_app((self.default_app_id)(), channel_id, from_pts)
    }

    pub fn channel_updates_since_for_app(
        &self,
        app_id: i64,
        channel_id: i64,
        from_pts: i64,
    ) -> UpdateSlice {
        let app_id = self.normalize_app_id(app_id);
        let guard = self.channel_updates.read();
        let queue = match guard.get(&(app_id, channel_id)) {
            Some(queue) => queue,
            None => {
                return UpdateSlice {
                    updates: Vec::new(),
                    earliest_pts: None,
                    has_gap: false,
                }
            }
        };

        let earliest_pts = queue.front().map(|item| item.pts);
        let mut expected_pts = from_pts.saturating_add(1);
        let mut has_gap = false;
        let mut updates = Vec::new();
        for item in queue.iter().filter(|item| item.pts > from_pts) {
            if item.pts < expected_pts {
                continue;
            }
            if item.pts > expected_pts {
                has_gap = true;
                break;
            }
            updates.push(item.update.clone());
            expected_pts = expected_pts.saturating_add(1);
        }

        UpdateSlice {
            updates,
            earliest_pts,
            has_gap,
        }
    }

    pub fn qts_updates_since(&self, user_id: i64, from_qts: i64) -> UpdateSlice {
        let app_id = (self.default_app_id)();
        self.qts_updates_since_for_app_device(app_id, user_id, 0, from_qts)
    }

    pub fn qts_updates_since_for_app(
        &self,
        app_id: i64,
        user_id: i64,
        from_qts: i64,
    ) -> UpdateSlice {
        self.qts_updates_since_for_app_device(app_id, user_id, 0, from_qts)
    }

    pub fn qts_updates_since_for_app_device(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
        from_qts: i64,
    ) -> UpdateSlice {
        let guard = self.qts_updates.read();
        let queue = match self
            .read_qts_updates_queue_with_legacy_fallback(&guard, app_id, user_id, device_id)
        {
            Some(queue) => queue,
            None => {
                return UpdateSlice {
                    updates: Vec::new(),
                    earliest_pts: None,
                    has_gap: false,
                }
            }
        };

        let earliest_pts = queue.front().map(|item| item.qts);
        let mut expected_qts = from_qts.saturating_add(1);
        let mut has_gap = false;
        let mut updates = Vec::new();
        for item in queue.iter().filter(|item| item.qts > from_qts) {
            if item.qts < expected_qts {
                continue;
            }
            if item.qts > expected_qts {
                has_gap = true;
                break;
            }
            updates.push(item.update.clone());
            expected_qts = expected_qts.saturating_add(1);
        }

        UpdateSlice {
            updates,
            earliest_pts,
            has_gap,
        }
    }

    /// Uses the host default when a legacy request omits its application ID.
    fn normalize_app_id(&self, app_id: i64) -> i64 {
        if app_id > 0 {
            app_id
        } else {
            (self.default_app_id)()
        }
    }

    fn read_qts_with_legacy_fallback(
        &self,
        app_id: i64,
        user_id: i64,
        device_id: i64,
    ) -> Option<i64> {
        let guard = self.qts_state.read();
        for key in qts_scope_candidates(app_id, user_id, device_id) {
            if let Some(value) = guard.get(&key) {
                return Some(*value);
            }
        }
        None
    }

    fn read_qts_updates_queue_with_legacy_fallback<'a>(
        &self,
        guard: &'a HashMap<QtsScopeKey, VecDeque<StoredQtsUpdate>>,
        app_id: i64,
        user_id: i64,
        device_id: i64,
    ) -> Option<&'a VecDeque<StoredQtsUpdate>> {
        for key in qts_scope_candidates(app_id, user_id, device_id) {
            if let Some(queue) = guard.get(&key) {
                return Some(queue);
            }
        }
        None
    }

    fn load_state_from_store(&self, _scope: AccountScopeKey) -> Option<UpdateState> {
        None
    }

    fn load_channel_state_from_store(&self, _scope: ChannelScopeKey) -> Option<ChannelState> {
        None
    }

    fn persist_state(&self, _scope: AccountScopeKey, _snapshot: UpdateStateSnapshot) {}

    fn persist_channel_state(&self, _scope: ChannelScopeKey, _snapshot: ChannelStateSnapshot) {}
}

impl Default for UpdateStateManager {
    fn default() -> Self {
        Self::new()
    }
}

fn current_timestamp_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An account can participate in two host applications with independent cursors.
    #[test]
    fn should_isolate_the_legacy_account_cursor_by_host_application() {
        let state = UpdateStateManager::with_default_app_id(|| 41);
        let user_id = 99;
        let default = state.next_state_for_user(user_id);
        assert_eq!((default.pts, default.seq), (1, 1));
        assert_eq!(state.get_state_for_app_user(42, user_id), None);
        let second = state.next_qts_for_app_user_device(42, user_id, 7);
        assert_eq!((second.pts, second.seq, second.qts), (0, 0, 1));
        assert_eq!(state.get_state(user_id), Some(default));
    }

    /// Both implicit legacy paths resolve the app for this state manager.
    #[test]
    fn should_use_the_host_default_for_channel_and_device_state() {
        let configured_app_id = 77;
        let state = UpdateStateManager::with_default_app_id(move || configured_app_id);
        let channel = state.next_channel_state(101);
        assert_eq!(state.get_channel_state_for_app(77, 101), Some(channel));
        assert_eq!(state.get_channel_state_for_app(1, 101), None);
        assert_eq!(state.next_qts_for_user(99).qts, 1);
        assert_eq!(state.get_state_for_app_user(77, 99).unwrap().qts, 1);
        assert_eq!(state.get_state_for_app_user(1, 99), None);
    }

    #[test]
    fn test_next_state_increments() {
        let manager = UpdateStateManager::new();
        let first = manager.next_state_for_user(1);
        let second = manager.next_state_for_user(1);

        assert_eq!(first.pts + 1, second.pts);
        assert_eq!(first.seq + 1, second.seq);
        assert!(second.date >= first.date);
    }

    #[test]
    fn test_next_qts_increments() {
        let manager = UpdateStateManager::new();
        let first = manager.next_qts_for_user(1);
        let second = manager.next_qts_for_user(1);

        assert_eq!(first.qts + 1, second.qts);
        assert_eq!(first.pts, second.pts);
        assert_eq!(first.seq, second.seq);
        assert!(second.date >= first.date);
    }

    #[test]
    fn test_updates_since() {
        let manager = UpdateStateManager::new();

        let update = UkUpdate { kind: None };
        manager.record_update(1, 1, update.clone());
        manager.record_update(1, 2, update.clone());

        let slice = manager.updates_since(1, 1);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_channel_state_increments() {
        let manager = UpdateStateManager::new();
        let first = manager.next_channel_state(10);
        let second = manager.next_channel_state(10);

        assert_eq!(first.pts + 1, second.pts);
        assert!(second.date >= first.date);
    }

    #[test]
    fn test_channel_updates_since() {
        let manager = UpdateStateManager::new();

        let update = UkUpdate { kind: None };
        manager.record_channel_update(99, 5, update.clone());
        manager.record_channel_update(99, 6, update);

        let slice = manager.channel_updates_since(99, 5);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(5));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_updates_since_detects_gap() {
        let manager = UpdateStateManager::new();

        let update = UkUpdate { kind: None };
        manager.record_update(1, 2, update.clone());
        manager.record_update(1, 4, update);

        let slice = manager.updates_since(1, 1);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(2));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_channel_updates_since_detects_gap() {
        let manager = UpdateStateManager::new();

        let update = UkUpdate { kind: None };
        manager.record_channel_update(99, 2, update.clone());
        manager.record_channel_update(99, 4, update);

        let slice = manager.channel_updates_since(99, 1);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(2));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_since() {
        let manager = UpdateStateManager::new();

        let update = UkUpdate { kind: None };
        manager.record_qts_update(1, 1, update.clone());
        manager.record_qts_update(1, 2, update);

        let slice = manager.qts_updates_since(1, 1);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_since_detects_gap() {
        let manager = UpdateStateManager::new();

        let update = UkUpdate { kind: None };
        manager.record_qts_update(1, 2, update.clone());
        manager.record_qts_update(1, 4, update);

        let slice = manager.qts_updates_since(1, 1);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(2));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_legacy_wrappers_use_non_zero_default_app_scope() {
        let manager = UpdateStateManager::new();
        let update = UkUpdate { kind: None };

        manager.record_qts_update(1, 1, update);

        let legacy_zero_scope = manager.qts_updates_since_for_app_device(0, 1, 0, 0);
        assert!(legacy_zero_scope.updates.is_empty());

        let wrapper_scope = manager.qts_updates_since(1, 0);
        assert_eq!(wrapper_scope.updates.len(), 1);
    }

    #[test]
    fn test_qts_state_isolated_by_app_id() {
        let manager = UpdateStateManager::new();
        let a1 = manager.next_qts_for_app_user(1, 7);
        let a1_second = manager.next_qts_for_app_user(1, 7);
        let a2 = manager.next_qts_for_app_user(2, 7);

        assert_eq!(a1.qts, 1);
        assert_eq!(a1_second.qts, 2);
        assert_eq!(a2.qts, 1);
    }

    #[test]
    fn test_qts_state_isolated_by_device_id() {
        let manager = UpdateStateManager::new();
        let d1 = manager.next_qts_for_app_user_device(1, 7, 1001);
        let d1_second = manager.next_qts_for_app_user_device(1, 7, 1001);
        let d2 = manager.next_qts_for_app_user_device(1, 7, 2002);

        assert_eq!(d1.qts, 1);
        assert_eq!(d1_second.qts, 2);
        assert_eq!(d2.qts, 1);
    }

    #[test]
    fn test_qts_updates_isolated_by_device_id() {
        let manager = UpdateStateManager::new();
        let update = UkUpdate { kind: None };

        manager.record_qts_update_for_app_device(5, 9, 1001, 1, update.clone());
        manager.record_qts_update_for_app_device(5, 9, 2002, 1, update);

        let d1 = manager.qts_updates_since_for_app_device(5, 9, 1001, 0);
        let d2 = manager.qts_updates_since_for_app_device(5, 9, 2002, 0);
        assert_eq!(d1.updates.len(), 1);
        assert_eq!(d2.updates.len(), 1);

        let legacy = manager.qts_updates_since_for_app(5, 9, 0);
        assert!(legacy.updates.is_empty());
    }

    #[test]
    fn test_qts_legacy_scope_compatibility() {
        let manager = UpdateStateManager::new();
        let update = UkUpdate { kind: None };
        let snapshot = manager.next_qts_for_app_user(6, 10);
        manager.record_qts_update_for_app(6, 10, snapshot.qts, update);

        let legacy = manager.qts_updates_since_for_app(6, 10, 0);
        assert_eq!(legacy.updates.len(), 1);
        let scoped = manager.qts_updates_since_for_app_device(6, 10, 0, 0);
        assert_eq!(scoped.updates.len(), 1);
    }

    #[test]
    fn test_qts_state_default_wrapper_reads_app_zero_legacy_scope() {
        let manager = UpdateStateManager::new();
        manager.next_qts_for_app_user_device(0, 33, 0);

        let snapshot = manager
            .get_state(33)
            .expect("state should be readable via default wrapper");
        assert_eq!(snapshot.qts, 1);
    }

    #[test]
    fn test_qts_updates_default_wrapper_reads_app_zero_legacy_scope() {
        let manager = UpdateStateManager::new();
        manager.record_qts_update_for_app_device(0, 33, 0, 1, UkUpdate { kind: None });

        let slice = manager.qts_updates_since(33, 0);
        assert_eq!(slice.updates.len(), 1);
    }

    #[test]
    fn test_qts_state_prefers_scoped_app_over_app_zero_fallback() {
        let manager = UpdateStateManager::new();
        manager.next_qts_for_app_user_device(0, 44, 0);
        manager.next_qts_for_app_user_device(5, 44, 0);
        manager.next_qts_for_app_user_device(5, 44, 0);

        let snapshot = manager
            .get_state_for_app_user_device(5, 44, 0)
            .expect("state should exist");
        assert_eq!(snapshot.qts, 2);
    }

    #[test]
    fn test_qts_state_prefers_exact_app_device_scope_over_fallback_candidates() {
        let manager = UpdateStateManager::new();

        manager.next_qts_for_app_user_device(9, 55, 5);
        manager.next_qts_for_app_user_device(9, 55, 5);

        manager.next_qts_for_app_user_device(9, 55, 0);
        manager.next_qts_for_app_user_device(9, 55, 0);
        manager.next_qts_for_app_user_device(9, 55, 0);

        manager.next_qts_for_app_user_device(0, 55, 5);
        manager.next_qts_for_app_user_device(0, 55, 5);
        manager.next_qts_for_app_user_device(0, 55, 5);
        manager.next_qts_for_app_user_device(0, 55, 5);

        manager.next_qts_for_app_user_device(0, 55, 0);
        manager.next_qts_for_app_user_device(0, 55, 0);
        manager.next_qts_for_app_user_device(0, 55, 0);
        manager.next_qts_for_app_user_device(0, 55, 0);
        manager.next_qts_for_app_user_device(0, 55, 0);

        let snapshot = manager
            .get_state_for_app_user_device(9, 55, 5)
            .expect("state should exist");
        assert_eq!(snapshot.qts, 2);
    }

    #[test]
    fn test_qts_updates_prefers_scoped_app_over_app_zero_fallback() {
        let manager = UpdateStateManager::new();
        manager.record_qts_update_for_app_device(0, 44, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(5, 44, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(5, 44, 0, 2, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(5, 44, 0, 0);
        assert_eq!(slice.updates.len(), 2);
    }

    #[test]
    fn test_qts_updates_prefers_exact_app_device_scope_over_fallback_candidates() {
        let manager = UpdateStateManager::new();

        manager.record_qts_update_for_app_device(9, 56, 5, 1, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(9, 56, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 56, 0, 2, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 56, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 56, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 56, 5, 3, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 56, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 56, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 56, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 56, 0, 4, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 56, 5, 0);
        assert_eq!(slice.updates.len(), 1);
    }

    #[test]
    fn test_qts_updates_prefers_exact_app_device_scope_over_fallback_candidates_with_from_qts() {
        let manager = UpdateStateManager::new();

        manager.record_qts_update_for_app_device(9, 57, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 57, 5, 2, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(9, 57, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 57, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 57, 0, 3, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 57, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 57, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 57, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 57, 5, 4, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 57, 5, 1);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_app_device_scope_gap_semantics_over_fallback_candidates() {
        let manager = UpdateStateManager::new();

        manager.record_qts_update_for_app_device(9, 58, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 58, 5, 2, UkUpdate { kind: None });

        // Fallback queues contain gaps, but exact queue is contiguous.
        manager.record_qts_update_for_app_device(9, 58, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 58, 0, 3, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 58, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 58, 5, 4, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 58, 5, 0);
        assert_eq!(slice.updates.len(), 2);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_over_app0_same_device_fallback() {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue; fallback candidates both exist.
        manager.record_qts_update_for_app_device(9, 59, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 59, 0, 2, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 59, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 59, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 59, 5, 3, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 59, 5, 0);
        assert_eq!(slice.updates.len(), 2);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_falls_back_to_app0_same_device_when_same_app_device0_missing() {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue and no same-app device0 queue.
        manager.record_qts_update_for_app_device(0, 60, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 60, 5, 2, UkUpdate { kind: None });

        // app0 device0 also exists but should be lower priority than app0 same-device.
        manager.record_qts_update_for_app_device(0, 60, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 60, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 60, 0, 3, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 60, 5, 0);
        assert_eq!(slice.updates.len(), 2);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_fallback_to_app0_same_device_with_from_qts_boundary() {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue and no same-app device0 queue.
        manager.record_qts_update_for_app_device(0, 61, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 61, 5, 2, UkUpdate { kind: None });

        // app0 device0 exists as lower-priority fallback and has more data.
        manager.record_qts_update_for_app_device(0, 61, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 61, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 61, 0, 3, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 61, 5, 1);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_fallback_to_app0_same_device_gap_semantics_with_from_qts() {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue and no same-app device0 queue.
        manager.record_qts_update_for_app_device(0, 62, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 62, 5, 2, UkUpdate { kind: None });

        // Lower-priority fallback contains a gap after from_qts=1.
        manager.record_qts_update_for_app_device(0, 62, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 62, 0, 3, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 62, 5, 1);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_app0_same_device_gap_over_app0_device0_contiguous() {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue and no same-app device0 queue.
        manager.record_qts_update_for_app_device(0, 63, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 63, 5, 3, UkUpdate { kind: None });

        // Lower-priority fallback is contiguous but should not be selected.
        manager.record_qts_update_for_app_device(0, 63, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 63, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 63, 0, 3, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 63, 5, 0);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_app0_same_device_missing_start_over_app0_device0_contiguous() {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue and no same-app device0 queue.
        // Higher-priority fallback misses expected start for from_qts=1.
        manager.record_qts_update_for_app_device(0, 64, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 64, 5, 4, UkUpdate { kind: None });

        // Lower-priority fallback is contiguous but should not be selected.
        manager.record_qts_update_for_app_device(0, 64, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 64, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 64, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 64, 0, 4, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 64, 5, 1);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(3));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_missing_start_over_app0_same_device_contiguous() {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue.
        // Higher-priority fallback (same-app+device0) misses expected start for from_qts=1.
        manager.record_qts_update_for_app_device(9, 65, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 65, 0, 4, UkUpdate { kind: None });

        // Lower-priority fallback is contiguous but should not be selected.
        manager.record_qts_update_for_app_device(0, 65, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 65, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 65, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 65, 5, 4, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 65, 5, 1);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(3));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_missing_start_over_app0_same_device_from_zero() {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue.
        // Higher-priority fallback (same-app+device0) misses expected start for from_qts=0.
        manager.record_qts_update_for_app_device(9, 66, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 66, 0, 3, UkUpdate { kind: None });

        // Lower-priority fallback is contiguous but should not be selected.
        manager.record_qts_update_for_app_device(0, 66, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 66, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 66, 5, 3, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 66, 5, 0);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(2));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_gap_over_app0_same_device_contiguous() {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue.
        // Higher-priority fallback (same-app+device0) has a gap.
        manager.record_qts_update_for_app_device(9, 67, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 67, 0, 3, UkUpdate { kind: None });

        // Lower-priority fallback is contiguous but should not be selected.
        manager.record_qts_update_for_app_device(0, 67, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 67, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 67, 5, 3, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 67, 5, 0);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_gap_over_app0_same_device_contiguous_with_from_qts(
    ) {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue.
        // Higher-priority fallback (same-app+device0) has a gap after from_qts=1.
        manager.record_qts_update_for_app_device(9, 68, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 68, 0, 3, UkUpdate { kind: None });

        // Lower-priority fallback is contiguous but should not be selected.
        manager.record_qts_update_for_app_device(0, 68, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 68, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 68, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 68, 5, 4, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 68, 5, 1);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_missing_start_over_app0_device0_contiguous_with_from_qts(
    ) {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue.
        // Higher-priority fallback (same-app+device0) misses expected start for from_qts=1.
        manager.record_qts_update_for_app_device(9, 69, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 69, 0, 4, UkUpdate { kind: None });

        // Lower-priority fallback is contiguous but should not be selected.
        manager.record_qts_update_for_app_device(0, 69, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 69, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 69, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 69, 0, 4, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 69, 5, 1);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(3));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_gap_over_app0_device0_contiguous_from_zero() {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue.
        // Higher-priority fallback (same-app+device0) has a gap.
        manager.record_qts_update_for_app_device(9, 70, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 70, 0, 3, UkUpdate { kind: None });

        // Lower-priority fallback is contiguous but should not be selected.
        manager.record_qts_update_for_app_device(0, 70, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 70, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 70, 0, 3, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 70, 5, 0);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_missing_start_over_app0_device0_contiguous_from_zero(
    ) {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue.
        // Higher-priority fallback (same-app+device0) misses expected start for from_qts=0.
        manager.record_qts_update_for_app_device(9, 71, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 71, 0, 3, UkUpdate { kind: None });

        // Lower-priority fallback is contiguous but should not be selected.
        manager.record_qts_update_for_app_device(0, 71, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 71, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 71, 0, 3, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 71, 5, 0);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(2));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_gap_over_app0_device0_contiguous_with_from_qts() {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue.
        // Higher-priority fallback (same-app+device0) has a gap after from_qts=1.
        manager.record_qts_update_for_app_device(9, 72, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 72, 0, 3, UkUpdate { kind: None });

        // Lower-priority fallback is contiguous but should not be selected.
        manager.record_qts_update_for_app_device(0, 72, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 72, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 72, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 72, 0, 4, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 72, 5, 1);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_gap_after_stale_prefix_over_app0_device0_contiguous_with_from_qts(
    ) {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue.
        // Higher-priority fallback (same-app+device0) has stale prefix and a gap after from_qts=2.
        manager.record_qts_update_for_app_device(9, 73, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 73, 0, 4, UkUpdate { kind: None });

        // Lower-priority fallback is contiguous but should not be selected.
        manager.record_qts_update_for_app_device(0, 73, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 73, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 73, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 73, 0, 4, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 73, 5, 2);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_missing_start_after_stale_prefix_over_app0_device0_contiguous_with_from_qts(
    ) {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue.
        // Higher-priority fallback (same-app+device0) has stale prefix and misses expected start for from_qts=2.
        manager.record_qts_update_for_app_device(9, 74, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 74, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 74, 0, 5, UkUpdate { kind: None });

        // Lower-priority fallback is contiguous but should not be selected.
        manager.record_qts_update_for_app_device(0, 74, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 74, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 74, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 74, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 74, 0, 5, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 74, 5, 2);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_gap_after_stale_prefix_over_app0_same_device_contiguous_with_from_qts(
    ) {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue.
        // Higher-priority fallback (same-app+device0) has stale prefix and a gap after from_qts=2.
        manager.record_qts_update_for_app_device(9, 75, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 75, 0, 4, UkUpdate { kind: None });

        // Lower-priority fallback is contiguous but should not be selected.
        manager.record_qts_update_for_app_device(0, 75, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 75, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 75, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 75, 5, 4, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 75, 5, 2);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_missing_start_after_stale_prefix_over_app0_same_device_contiguous_with_from_qts(
    ) {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue.
        // Higher-priority fallback (same-app+device0) has stale prefix and misses expected start for from_qts=2.
        manager.record_qts_update_for_app_device(9, 76, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 76, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 76, 0, 5, UkUpdate { kind: None });

        // Lower-priority fallback is contiguous but should not be selected.
        manager.record_qts_update_for_app_device(0, 76, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 76, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 76, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 76, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 76, 5, 5, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 76, 5, 2);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_contiguous_after_stale_prefix_over_app0_same_device_contiguous_with_from_qts(
    ) {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue.
        // Higher-priority fallback (same-app+device0) has stale prefix but is contiguous after from_qts=2.
        manager.record_qts_update_for_app_device(9, 77, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 77, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 77, 0, 4, UkUpdate { kind: None });

        // Lower-priority fallback is also contiguous but should not be selected.
        manager.record_qts_update_for_app_device(0, 77, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 77, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 77, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 77, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 77, 5, 5, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 77, 5, 2);
        assert_eq!(slice.updates.len(), 2);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_contiguous_after_stale_prefix_over_app0_device0_contiguous_with_from_qts(
    ) {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue.
        // Higher-priority fallback (same-app+device0) has stale prefix but is contiguous after from_qts=2.
        manager.record_qts_update_for_app_device(9, 78, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 78, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 78, 0, 4, UkUpdate { kind: None });

        // Lower-priority fallback is also contiguous but should not be selected.
        manager.record_qts_update_for_app_device(0, 78, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 78, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 78, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 78, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 78, 0, 5, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 78, 5, 2);
        assert_eq!(slice.updates.len(), 2);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_exhausted_after_from_qts_over_app0_same_device_newer_tail(
    ) {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue.
        // Higher-priority fallback (same-app+device0) has no updates after from_qts=2.
        manager.record_qts_update_for_app_device(9, 79, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 79, 0, 2, UkUpdate { kind: None });

        // Lower-priority fallback has newer contiguous tail but should not be selected.
        manager.record_qts_update_for_app_device(0, 79, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 79, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 79, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 79, 5, 4, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 79, 5, 2);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_same_app_device0_exhausted_after_from_qts_over_app0_device0_newer_tail(
    ) {
        let manager = UpdateStateManager::new();

        // No exact (app=9,device=5) queue.
        // Higher-priority fallback (same-app+device0) has no updates after from_qts=2.
        manager.record_qts_update_for_app_device(9, 80, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 80, 0, 2, UkUpdate { kind: None });

        // Lower-priority fallback has newer contiguous tail but should not be selected.
        manager.record_qts_update_for_app_device(0, 80, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 80, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 80, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 80, 0, 4, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 80, 5, 2);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_from_qts_over_same_app_device0_newer_tail() {
        let manager = UpdateStateManager::new();

        // Higher-priority exact queue (app=9,device=5) has no updates after from_qts=2.
        manager.record_qts_update_for_app_device(9, 81, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 81, 5, 2, UkUpdate { kind: None });

        // Lower-priority fallback has newer contiguous tail but should not be selected.
        manager.record_qts_update_for_app_device(9, 81, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 81, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 81, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 81, 0, 4, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 81, 5, 2);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_from_qts_over_app0_same_device_newer_tail() {
        let manager = UpdateStateManager::new();

        // Higher-priority exact queue (app=9,device=5) has no updates after from_qts=2.
        manager.record_qts_update_for_app_device(9, 82, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 82, 5, 2, UkUpdate { kind: None });

        // Lower-priority fallback has newer contiguous tail but should not be selected.
        manager.record_qts_update_for_app_device(0, 82, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 82, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 82, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 82, 5, 4, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 82, 5, 2);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_from_qts_over_app0_device0_newer_tail() {
        let manager = UpdateStateManager::new();

        // Higher-priority exact queue (app=9,device=5) has no updates after from_qts=2.
        manager.record_qts_update_for_app_device(9, 83, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 83, 5, 2, UkUpdate { kind: None });

        // Lower-priority fallback has newer contiguous tail but should not be selected.
        manager.record_qts_update_for_app_device(0, 83, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 83, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 83, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 83, 0, 4, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 83, 5, 2);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_from_qts_over_all_lower_priority_newer_tails()
    {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue (app=9,device=5) has no updates after from_qts=2.
        manager.record_qts_update_for_app_device(9, 84, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 84, 5, 2, UkUpdate { kind: None });

        // All lower-priority fallbacks have newer contiguous tails but should never be selected.
        manager.record_qts_update_for_app_device(9, 84, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 84, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 84, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 84, 0, 4, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 84, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 84, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 84, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 84, 5, 4, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 84, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 84, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 84, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 84, 0, 4, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 84, 5, 2);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(1));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_from_qts_preserves_exact_earliest_over_lower_priority_prefix(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has no updates after from_qts=3 and starts at qts=2.
        manager.record_qts_update_for_app_device(9, 85, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 85, 5, 3, UkUpdate { kind: None });

        // Lower-priority fallback has a longer prefix and newer tail but should not be selected.
        manager.record_qts_update_for_app_device(0, 85, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 85, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 85, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 85, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 85, 0, 5, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 85, 5, 3);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(2));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_from_qts_preserves_exact_earliest_over_same_app_device0_prefix(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has no updates after from_qts=4 and starts at qts=3.
        manager.record_qts_update_for_app_device(9, 86, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 86, 5, 4, UkUpdate { kind: None });

        // Lower-priority same-app+device0 fallback has a longer prefix and newer tail.
        manager.record_qts_update_for_app_device(9, 86, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 86, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 86, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 86, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 86, 0, 5, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 86, 5, 4);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(3));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_from_qts_preserves_exact_earliest_over_app0_same_device_prefix(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has no updates after from_qts=5 and starts at qts=4.
        manager.record_qts_update_for_app_device(9, 87, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 87, 5, 5, UkUpdate { kind: None });

        // Lower-priority app0+same-device fallback has a longer prefix and newer tail.
        manager.record_qts_update_for_app_device(0, 87, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 87, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 87, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 87, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 87, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 87, 5, 6, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 87, 5, 5);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(4));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_from_qts_preserves_exact_earliest_over_app0_device0_prefix(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has no updates after from_qts=6 and starts at qts=5.
        manager.record_qts_update_for_app_device(9, 88, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 88, 5, 6, UkUpdate { kind: None });

        // Lower-priority app0+device0 fallback has a longer prefix and newer tail.
        manager.record_qts_update_for_app_device(0, 88, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 88, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 88, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 88, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 88, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 88, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 88, 0, 7, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 88, 5, 6);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(5));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_from_qts_preserves_exact_earliest_over_all_lower_priority_prefixes(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has no updates after from_qts=7 and starts at qts=6.
        manager.record_qts_update_for_app_device(9, 89, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 89, 5, 7, UkUpdate { kind: None });

        // All lower-priority fallback queues have longer prefixes and newer tails.
        manager.record_qts_update_for_app_device(9, 89, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 89, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 89, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 89, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 89, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 89, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 89, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 89, 0, 8, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 89, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 5, 9, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 89, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 89, 0, 10, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 89, 5, 7);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(6));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_from_qts_preserves_exact_fields_over_all_lower_priority_gap_prefixes(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has no updates after from_qts=8 and starts at qts=7.
        manager.record_qts_update_for_app_device(9, 90, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 90, 5, 8, UkUpdate { kind: None });

        // All lower-priority fallback queues have prefix/gap patterns and newer tails.
        manager.record_qts_update_for_app_device(9, 90, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 90, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 90, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 90, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 90, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 90, 0, 9, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 90, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 90, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 90, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 90, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 90, 5, 10, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 90, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 90, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 90, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 90, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 90, 0, 11, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 90, 5, 8);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(7));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_missing_start_from_zero_over_all_lower_priority_contiguous_candidates(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue starts at qts=2 (missing start for from_qts=0).
        manager.record_qts_update_for_app_device(9, 91, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 91, 5, 3, UkUpdate { kind: None });

        // All lower-priority fallback queues are contiguous but should not be selected.
        manager.record_qts_update_for_app_device(9, 91, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 91, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 91, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 91, 0, 4, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 91, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 91, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 91, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 91, 5, 4, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 91, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 91, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 91, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 91, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 91, 0, 5, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 91, 5, 0);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(2));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_missing_start_after_from_qts_over_all_lower_priority_contiguous_candidates(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue misses expected start for from_qts=3 (expected 4).
        manager.record_qts_update_for_app_device(9, 92, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 92, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 92, 5, 6, UkUpdate { kind: None });

        // All lower-priority fallback queues are contiguous after from_qts=3 but should not be selected.
        manager.record_qts_update_for_app_device(9, 92, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 92, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 92, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 92, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 92, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 92, 0, 6, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 92, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 92, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 92, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 92, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 92, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 92, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 92, 5, 7, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 92, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 92, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 92, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 92, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 92, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 92, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 92, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 92, 0, 8, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 92, 5, 3);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(2));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_gap_after_from_qts_over_all_lower_priority_contiguous_candidates(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has a gap after from_qts=3 (has 4, misses 5, then 6).
        manager.record_qts_update_for_app_device(9, 93, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 93, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 93, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 93, 5, 6, UkUpdate { kind: None });

        // All lower-priority fallback queues are contiguous after from_qts=3 but should not be selected.
        manager.record_qts_update_for_app_device(9, 93, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 93, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 93, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 93, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 93, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 93, 0, 6, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 93, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 93, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 93, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 93, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 93, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 93, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 93, 5, 7, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 93, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 93, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 93, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 93, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 93, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 93, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 93, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 93, 0, 8, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 93, 5, 3);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(2));
        assert!(slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_contiguous_after_stale_prefix_over_all_lower_priority_contiguous_candidates(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and is contiguous after from_qts=4.
        manager.record_qts_update_for_app_device(9, 94, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 94, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 94, 5, 6, UkUpdate { kind: None });

        // All lower-priority fallback queues are contiguous with longer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 94, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 94, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 94, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 94, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 94, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 94, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 94, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 94, 0, 8, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 94, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 5, 9, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 94, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 94, 0, 10, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 94, 5, 4);
        assert_eq!(slice.updates.len(), 2);
        assert_eq!(slice.earliest_pts, Some(3));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_contiguous_after_stale_prefix_over_all_lower_priority_gap_candidates(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and is contiguous after from_qts=4.
        manager.record_qts_update_for_app_device(9, 95, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 95, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 95, 5, 6, UkUpdate { kind: None });

        // All lower-priority fallback queues contain gaps and should not be selected.
        manager.record_qts_update_for_app_device(9, 95, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 95, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 95, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 95, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 95, 0, 7, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 95, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 95, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 95, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 95, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 95, 5, 8, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 95, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 95, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 95, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 95, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 95, 0, 9, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 95, 5, 4);
        assert_eq!(slice.updates.len(), 2);
        assert_eq!(slice.earliest_pts, Some(3));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_contiguous_after_stale_prefix_over_all_lower_priority_missing_start_candidates(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and is contiguous after from_qts=4.
        manager.record_qts_update_for_app_device(9, 96, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 96, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 96, 5, 6, UkUpdate { kind: None });

        // All lower-priority fallback queues miss expected start qts=5 and should not be selected.
        manager.record_qts_update_for_app_device(9, 96, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 96, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 96, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 96, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 96, 0, 7, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 96, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 96, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 96, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 96, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 96, 5, 8, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 96, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 96, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 96, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 96, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 96, 0, 9, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 96, 5, 4);
        assert_eq!(slice.updates.len(), 2);
        assert_eq!(slice.earliest_pts, Some(3));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_contiguous_after_stale_prefix_over_all_lower_priority_mixed_candidates(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and is contiguous after from_qts=4.
        manager.record_qts_update_for_app_device(9, 97, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 97, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 97, 5, 6, UkUpdate { kind: None });

        // Lower-priority same-app+device0 candidate is contiguous.
        manager.record_qts_update_for_app_device(9, 97, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 97, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 97, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 97, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 97, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 97, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 97, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 97, 0, 8, UkUpdate { kind: None });

        // Lower-priority app0+same-device candidate has gaps.
        manager.record_qts_update_for_app_device(0, 97, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 97, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 97, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 97, 5, 7, UkUpdate { kind: None });

        // Lower-priority app0+device0 candidate misses expected start qts=5.
        manager.record_qts_update_for_app_device(0, 97, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 97, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 97, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 97, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 97, 0, 9, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 97, 5, 4);
        assert_eq!(slice.updates.len(), 2);
        assert_eq!(slice.earliest_pts, Some(3));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_single_tail_after_stale_prefix_over_all_lower_priority_mixed_candidates(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and only one contiguous update after from_qts=4.
        manager.record_qts_update_for_app_device(9, 98, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 98, 5, 5, UkUpdate { kind: None });

        // Lower-priority same-app+device0 candidate is contiguous with longer tail.
        manager.record_qts_update_for_app_device(9, 98, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 98, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 98, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 98, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 98, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 98, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 98, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 98, 0, 8, UkUpdate { kind: None });

        // Lower-priority app0+same-device candidate has gaps.
        manager.record_qts_update_for_app_device(0, 98, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 98, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 98, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 98, 5, 7, UkUpdate { kind: None });

        // Lower-priority app0+device0 candidate misses expected start qts=5.
        manager.record_qts_update_for_app_device(0, 98, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 98, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 98, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 98, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 98, 0, 9, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 98, 5, 4);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(3));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_single_tail_after_stale_prefix_over_all_lower_priority_contiguous_candidates(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and only one contiguous update after from_qts=5.
        manager.record_qts_update_for_app_device(9, 99, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 99, 5, 6, UkUpdate { kind: None });

        // All lower-priority fallback queues are contiguous with longer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 99, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 99, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 99, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 99, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 99, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 99, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 99, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 99, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 99, 0, 9, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 99, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 5, 10, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 99, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 99, 0, 11, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 99, 5, 5);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(4));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_single_tail_after_stale_prefix_over_all_lower_priority_gap_candidates(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and only one contiguous update after from_qts=5.
        manager.record_qts_update_for_app_device(9, 100, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 100, 5, 6, UkUpdate { kind: None });

        // All lower-priority fallback queues contain gaps and should not be selected.
        manager.record_qts_update_for_app_device(9, 100, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 100, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 100, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 100, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 100, 0, 8, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 100, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 100, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 100, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 100, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 100, 5, 9, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 100, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 100, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 100, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 100, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 100, 0, 10, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 100, 5, 5);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(4));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_single_tail_after_stale_prefix_over_all_lower_priority_missing_start_candidates(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and only one contiguous update after from_qts=5.
        manager.record_qts_update_for_app_device(9, 101, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 101, 5, 6, UkUpdate { kind: None });

        // All lower-priority fallback queues miss expected start qts=6 and should not be selected.
        manager.record_qts_update_for_app_device(9, 101, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 101, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 101, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 101, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 101, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 101, 0, 8, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 101, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 101, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 101, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 101, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 101, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 101, 5, 9, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 101, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 101, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 101, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 101, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 101, 0, 10, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 101, 5, 5);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(4));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_single_tail_after_stale_prefix_with_from_qts_boundary_over_all_lower_priority_mixed_candidates(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and only one contiguous update after from_qts=5.
        manager.record_qts_update_for_app_device(9, 102, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 102, 5, 6, UkUpdate { kind: None });

        // Lower-priority same-app+device0 candidate is contiguous with longer tail.
        manager.record_qts_update_for_app_device(9, 102, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 102, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 102, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 102, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 102, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 102, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 102, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 102, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 102, 0, 9, UkUpdate { kind: None });

        // Lower-priority app0+same-device candidate has gaps.
        manager.record_qts_update_for_app_device(0, 102, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 102, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 102, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 102, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 102, 5, 9, UkUpdate { kind: None });

        // Lower-priority app0+device0 candidate misses expected start qts=6.
        manager.record_qts_update_for_app_device(0, 102, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 102, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 102, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 102, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 102, 0, 10, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 102, 5, 5);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(4));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_single_tail_after_stale_prefix_with_higher_from_qts_boundary_over_all_lower_priority_contiguous_candidates(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and only one contiguous update after from_qts=6.
        manager.record_qts_update_for_app_device(9, 103, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 103, 5, 7, UkUpdate { kind: None });

        // All lower-priority fallback queues are contiguous with longer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 103, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 103, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 103, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 103, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 103, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 103, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 103, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 103, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 103, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 103, 0, 10, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 103, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 5, 11, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 103, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 103, 0, 12, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 103, 5, 6);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(5));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_single_tail_after_stale_prefix_with_higher_from_qts_boundary_over_all_lower_priority_gap_candidates(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and only one contiguous update after from_qts=6.
        manager.record_qts_update_for_app_device(9, 104, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 104, 5, 7, UkUpdate { kind: None });

        // All lower-priority fallback queues contain gaps and should not be selected.
        manager.record_qts_update_for_app_device(9, 104, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 104, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 104, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 104, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 104, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 104, 0, 10, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 104, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 104, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 104, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 104, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 104, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 104, 5, 11, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 104, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 104, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 104, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 104, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 104, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 104, 0, 12, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 104, 5, 6);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(5));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_single_tail_after_stale_prefix_with_higher_from_qts_boundary_over_all_lower_priority_missing_start_candidates(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and only one contiguous update after from_qts=6.
        manager.record_qts_update_for_app_device(9, 105, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 105, 5, 7, UkUpdate { kind: None });

        // All lower-priority fallback queues miss expected start qts=7 and should not be selected.
        manager.record_qts_update_for_app_device(9, 105, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 105, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 105, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 105, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 105, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 105, 0, 10, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 105, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 105, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 105, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 105, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 105, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 105, 5, 11, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 105, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 105, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 105, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 105, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 105, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 105, 0, 12, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 105, 5, 6);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(5));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_single_tail_after_stale_prefix_with_higher_from_qts_boundary_over_all_lower_priority_mixed_candidates(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and only one contiguous update after from_qts=6.
        manager.record_qts_update_for_app_device(9, 106, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 106, 5, 7, UkUpdate { kind: None });

        // Lower-priority same-app+device0 candidate is contiguous with longer tail.
        manager.record_qts_update_for_app_device(9, 106, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 106, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 106, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 106, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 106, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 106, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 106, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 106, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 106, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 106, 0, 10, UkUpdate { kind: None });

        // Lower-priority app0+same-device candidate has gaps.
        manager.record_qts_update_for_app_device(0, 106, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 106, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 106, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 106, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 106, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 106, 5, 11, UkUpdate { kind: None });

        // Lower-priority app0+device0 candidate misses expected start qts=7.
        manager.record_qts_update_for_app_device(0, 106, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 106, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 106, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 106, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 106, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 106, 0, 12, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 106, 5, 6);
        assert_eq!(slice.updates.len(), 1);
        assert_eq!(slice.earliest_pts, Some(5));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=7.
        manager.record_qts_update_for_app_device(9, 107, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 107, 5, 7, UkUpdate { kind: None });

        // Lower-priority same-app+device0 candidate has newer contiguous tail.
        manager.record_qts_update_for_app_device(9, 107, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 107, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 107, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 107, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 107, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 107, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 107, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 107, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 107, 0, 9, UkUpdate { kind: None });

        // Lower-priority app0+same-device candidate has gap pattern with newer tail.
        manager.record_qts_update_for_app_device(0, 107, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 107, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 107, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 107, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 107, 5, 9, UkUpdate { kind: None });

        // Lower-priority app0+device0 candidate misses starts and has newer tail.
        manager.record_qts_update_for_app_device(0, 107, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 107, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 107, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 107, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 107, 0, 10, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 107, 5, 7);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(5));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=8.
        manager.record_qts_update_for_app_device(9, 108, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 108, 5, 8, UkUpdate { kind: None });

        // All lower-priority fallback queues have newer contiguous tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 108, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 108, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 108, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 108, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 108, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 108, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 108, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 108, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 108, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 108, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 108, 0, 11, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 108, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 5, 12, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 108, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 108, 0, 13, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 108, 5, 8);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(6));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=9.
        manager.record_qts_update_for_app_device(9, 109, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 109, 5, 9, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 109, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 109, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 109, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 109, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 109, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 109, 0, 11, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 109, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 109, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 109, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 109, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 109, 5, 12, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 109, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 109, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 109, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 109, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 109, 0, 13, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 109, 5, 9);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(7));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=10.
        manager.record_qts_update_for_app_device(9, 110, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 110, 5, 10, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 110, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 110, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 110, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 110, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 110, 0, 11, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 110, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 110, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 110, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 110, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 110, 5, 12, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 110, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 110, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 110, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 110, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 110, 0, 13, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 110, 5, 10);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(8));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_even_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=11.
        manager.record_qts_update_for_app_device(9, 111, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 111, 5, 11, UkUpdate { kind: None });

        // Lower-priority same-app+device0 candidate has contiguous newer tail.
        manager.record_qts_update_for_app_device(9, 111, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 111, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 111, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 111, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 111, 0, 12, UkUpdate { kind: None });

        // Lower-priority app0+same-device candidate has gap-pattern newer tail.
        manager.record_qts_update_for_app_device(0, 111, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 111, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 111, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 111, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 111, 5, 13, UkUpdate { kind: None });

        // Lower-priority app0+device0 candidate has missing-start newer tail.
        manager.record_qts_update_for_app_device(0, 111, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 111, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 111, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 111, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 111, 0, 14, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 111, 5, 11);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(9));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_even_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=12.
        manager.record_qts_update_for_app_device(9, 112, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 112, 5, 12, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 112, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 112, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 112, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 112, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 112, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 112, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 112, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 112, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 112, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 112, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 112, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 112, 0, 13, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 112, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 5, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 5, 14, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 112, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 112, 0, 15, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 112, 5, 12);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(10));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_even_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=13.
        manager.record_qts_update_for_app_device(9, 113, 5, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 113, 5, 13, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 113, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 113, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 113, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 113, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 113, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 113, 0, 14, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 113, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 113, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 113, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 113, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 113, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 113, 5, 15, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 113, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 113, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 113, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 113, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 113, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 113, 0, 16, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 113, 5, 13);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(11));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_even_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=14.
        manager.record_qts_update_for_app_device(9, 114, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 114, 5, 14, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 114, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 114, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 114, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 114, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 114, 0, 15, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 114, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 114, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 114, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 114, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 114, 5, 16, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 114, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 114, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 114, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 114, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 114, 0, 17, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 114, 5, 14);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(12));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_further_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=15.
        manager.record_qts_update_for_app_device(9, 115, 5, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 115, 5, 15, UkUpdate { kind: None });

        // Lower-priority same-app+device0 candidate has contiguous newer tail.
        manager.record_qts_update_for_app_device(9, 115, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 115, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 115, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 115, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 115, 0, 16, UkUpdate { kind: None });

        // Lower-priority app0+same-device candidate has gap-pattern newer tail.
        manager.record_qts_update_for_app_device(0, 115, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 115, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 115, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 115, 5, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 115, 5, 17, UkUpdate { kind: None });

        // Lower-priority app0+device0 candidate has missing-start newer tail.
        manager.record_qts_update_for_app_device(0, 115, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 115, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 115, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 115, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 115, 0, 18, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 115, 5, 15);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(13));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_further_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=16.
        manager.record_qts_update_for_app_device(9, 116, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 116, 5, 16, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 116, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 116, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 116, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 116, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 116, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 116, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 116, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 116, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 116, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 116, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 116, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 116, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 116, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 116, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 116, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 116, 0, 17, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 116, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 5, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 5, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 5, 18, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 116, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 116, 0, 19, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 116, 5, 16);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(14));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_further_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=17.
        manager.record_qts_update_for_app_device(9, 117, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 117, 5, 17, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 117, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 117, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 117, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 117, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 117, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 117, 0, 18, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 117, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 117, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 117, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 117, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 117, 5, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 117, 5, 19, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 117, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 117, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 117, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 117, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 117, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 117, 0, 20, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 117, 5, 17);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(15));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_further_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=18.
        manager.record_qts_update_for_app_device(9, 118, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 118, 5, 18, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 118, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 118, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 118, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 118, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 118, 0, 21, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 118, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 118, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 118, 5, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 118, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 118, 5, 22, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 118, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 118, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 118, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 118, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 118, 0, 23, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 118, 5, 18);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(16));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_extreme_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=19.
        manager.record_qts_update_for_app_device(9, 119, 5, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 119, 5, 19, UkUpdate { kind: None });

        // Lower-priority same-app+device0 candidate has contiguous newer tail.
        manager.record_qts_update_for_app_device(9, 119, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 119, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 119, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 119, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 119, 0, 20, UkUpdate { kind: None });

        // Lower-priority app0+same-device candidate has gap-pattern newer tail.
        manager.record_qts_update_for_app_device(0, 119, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 119, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 119, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 119, 5, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 119, 5, 21, UkUpdate { kind: None });

        // Lower-priority app0+device0 candidate has missing-start newer tail.
        manager.record_qts_update_for_app_device(0, 119, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 119, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 119, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 119, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 119, 0, 22, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 119, 5, 19);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(17));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_extreme_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=20.
        manager.record_qts_update_for_app_device(9, 120, 5, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 5, 20, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 120, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 120, 0, 21, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 120, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 5, 22, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 120, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 120, 0, 23, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 120, 5, 20);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(18));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_extreme_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=21.
        manager.record_qts_update_for_app_device(9, 121, 5, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 121, 5, 21, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 121, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 121, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 121, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 121, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 121, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 121, 0, 22, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 121, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 121, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 121, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 121, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 121, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 121, 5, 23, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 121, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 121, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 121, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 121, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 121, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 121, 0, 24, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 121, 5, 21);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(19));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_extreme_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=22.
        manager.record_qts_update_for_app_device(9, 122, 5, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 122, 5, 22, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 122, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 122, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 122, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 122, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 122, 0, 23, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 122, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 122, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 122, 5, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 122, 5, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 122, 5, 24, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 122, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 122, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 122, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 122, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 122, 0, 25, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 122, 5, 22);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(20));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=23.
        manager.record_qts_update_for_app_device(9, 123, 5, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 123, 5, 23, UkUpdate { kind: None });

        // Lower-priority same-app+device0 candidate has contiguous newer tail.
        manager.record_qts_update_for_app_device(9, 123, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 123, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 123, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 123, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 123, 0, 24, UkUpdate { kind: None });

        // Lower-priority app0+same-device candidate has gap-pattern newer tail.
        manager.record_qts_update_for_app_device(0, 123, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 123, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 123, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 123, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 123, 5, 25, UkUpdate { kind: None });

        // Lower-priority app0+device0 candidate has missing-start newer tail.
        manager.record_qts_update_for_app_device(0, 123, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 123, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 123, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 123, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 123, 0, 26, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 123, 5, 23);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(21));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=24.
        manager.record_qts_update_for_app_device(9, 124, 5, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 5, 24, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 124, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 124, 0, 25, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 124, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 5, 26, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 124, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 124, 0, 27, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 124, 5, 24);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(22));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=25.
        manager.record_qts_update_for_app_device(9, 125, 5, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 125, 5, 25, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 125, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 125, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 125, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 125, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 125, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 125, 0, 26, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 125, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 125, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 125, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 125, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 125, 5, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 125, 5, 27, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 125, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 125, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 125, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 125, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 125, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 125, 0, 28, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 125, 5, 25);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(23));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=26.
        manager.record_qts_update_for_app_device(9, 126, 5, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 126, 5, 26, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 126, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 126, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 126, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 126, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 126, 0, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 126, 0, 29, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 126, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 126, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 126, 5, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 126, 5, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 126, 5, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 126, 5, 30, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 126, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 126, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 126, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 126, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 126, 0, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 126, 0, 31, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 126, 5, 26);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(24));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=27.
        manager.record_qts_update_for_app_device(9, 127, 5, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 127, 5, 27, UkUpdate { kind: None });

        // Lower-priority same-app+device0 candidate has contiguous newer tail.
        manager.record_qts_update_for_app_device(9, 127, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 127, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 127, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 127, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 127, 0, 28, UkUpdate { kind: None });

        // Lower-priority app0+same-device candidate has gap-pattern newer tail.
        manager.record_qts_update_for_app_device(0, 127, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 127, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 127, 5, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 127, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 127, 5, 29, UkUpdate { kind: None });

        // Lower-priority app0+device0 candidate has missing-start newer tail.
        manager.record_qts_update_for_app_device(0, 127, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 127, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 127, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 127, 0, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 127, 0, 30, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 127, 5, 27);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(25));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=28.
        manager.record_qts_update_for_app_device(9, 128, 5, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 5, 28, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 128, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 128, 0, 29, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 128, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 5, 30, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 128, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 128, 0, 31, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 128, 5, 28);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(26));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=29.
        manager.record_qts_update_for_app_device(9, 129, 5, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 129, 5, 29, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 129, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 129, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 129, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 129, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 129, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 129, 0, 30, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 129, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 129, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 129, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 129, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 129, 5, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 129, 5, 31, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 129, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 129, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 129, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 129, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 129, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 129, 0, 32, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 129, 5, 29);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(27));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=30.
        manager.record_qts_update_for_app_device(9, 130, 5, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 130, 5, 30, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 130, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 130, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 130, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 130, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 130, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 130, 0, 31, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 130, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 130, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 130, 5, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 130, 5, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 130, 5, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 130, 5, 32, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 130, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 130, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 130, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 130, 0, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 130, 0, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 130, 0, 33, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 130, 5, 30);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(28));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_missing_start_mix(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=31.
        manager.record_qts_update_for_app_device(9, 131, 5, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 5, 31, UkUpdate { kind: None });

        // All lower-priority fallback queues have mixed-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 131, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 131, 0, 32, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 131, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 131, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 131, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 131, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 131, 5, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 131, 5, 33, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 131, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 131, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 131, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 131, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 131, 0, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 131, 0, 34, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 131, 5, 31);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(29));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_deeper_boundary(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=32.
        manager.record_qts_update_for_app_device(9, 132, 5, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 5, 32, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 132, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 132, 0, 33, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 132, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 5, 34, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 132, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 132, 0, 35, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 132, 5, 32);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(30));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_deeper_boundary(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=33.
        manager.record_qts_update_for_app_device(9, 133, 5, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 133, 5, 33, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 133, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 133, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 133, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 133, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 133, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 133, 0, 34, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 133, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 133, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 133, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 133, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 133, 5, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 133, 5, 35, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 133, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 133, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 133, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 133, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 133, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 133, 0, 36, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 133, 5, 33);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(31));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_deeper_boundary(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=34.
        manager.record_qts_update_for_app_device(9, 134, 5, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 134, 5, 34, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 134, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 134, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 134, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 134, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 134, 0, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 134, 0, 35, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 134, 5, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 134, 5, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 134, 5, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 134, 5, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 134, 5, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 134, 5, 36, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 134, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 134, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 134, 0, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 134, 0, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 134, 0, 33, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 134, 0, 37, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 134, 5, 34);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(32));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_deeper_boundary(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=35.
        manager.record_qts_update_for_app_device(9, 135, 5, 33, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 5, 35, UkUpdate { kind: None });

        // All lower-priority fallback queues have mixed-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 135, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 135, 0, 36, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 135, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 135, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 135, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 135, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 135, 5, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 135, 5, 37, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 135, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 135, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 135, 0, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 135, 0, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 135, 0, 34, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 135, 0, 38, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 135, 5, 35);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(33));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_even_deeper_boundary(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=36.
        manager.record_qts_update_for_app_device(9, 136, 5, 34, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 5, 36, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 136, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 136, 0, 37, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 136, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 5, 38, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 136, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 136, 0, 39, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 136, 5, 36);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(34));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_even_deeper_boundary(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=37.
        manager.record_qts_update_for_app_device(9, 137, 5, 35, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 137, 5, 37, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 137, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 137, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 137, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 137, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 137, 0, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 137, 0, 38, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 137, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 137, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 137, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 137, 5, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 137, 5, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 137, 5, 39, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 137, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 137, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 137, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 137, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 137, 0, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 137, 0, 40, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 137, 5, 37);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(35));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_even_deeper_boundary(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=38.
        manager.record_qts_update_for_app_device(9, 138, 5, 36, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 138, 5, 38, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 138, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 138, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 138, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 138, 0, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 138, 0, 35, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 138, 0, 39, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 138, 5, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 138, 5, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 138, 5, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 138, 5, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 138, 5, 36, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 138, 5, 40, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 138, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 138, 0, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 138, 0, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 138, 0, 33, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 138, 0, 37, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 138, 0, 41, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 138, 5, 38);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(36));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_even_deeper_boundary(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=39.
        manager.record_qts_update_for_app_device(9, 139, 5, 37, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 5, 39, UkUpdate { kind: None });

        // All lower-priority fallback queues have mixed-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 139, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 139, 0, 40, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 139, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 139, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 139, 5, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 139, 5, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 139, 5, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 139, 5, 41, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 139, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 139, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 139, 0, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 139, 0, 34, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 139, 0, 38, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 139, 0, 42, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 139, 5, 39);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(37));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_ultra_deeper_boundary(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=40.
        manager.record_qts_update_for_app_device(9, 140, 5, 38, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 5, 40, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 140, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 140, 0, 41, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 140, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 5, 42, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 140, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 140, 0, 43, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 140, 5, 40);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(38));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_ultra_deeper_boundary(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=41.
        manager.record_qts_update_for_app_device(9, 141, 5, 39, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 141, 5, 41, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 141, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 141, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 141, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 141, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 141, 0, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 141, 0, 42, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 141, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 141, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 141, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 141, 5, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 141, 5, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 141, 5, 43, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 141, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 141, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 141, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 141, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 141, 0, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 141, 0, 44, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 141, 5, 41);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(39));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_ultra_deeper_boundary(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=42.
        manager.record_qts_update_for_app_device(9, 142, 5, 40, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 142, 5, 42, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 142, 0, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 142, 0, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 142, 0, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 142, 0, 35, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 142, 0, 39, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 142, 0, 43, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 142, 5, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 142, 5, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 142, 5, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 142, 5, 36, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 142, 5, 40, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 142, 5, 44, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 142, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 142, 0, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 142, 0, 33, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 142, 0, 37, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 142, 0, 41, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 142, 0, 45, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 142, 5, 42);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(40));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_ultra_deeper_boundary(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=43.
        manager.record_qts_update_for_app_device(9, 143, 5, 41, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 5, 43, UkUpdate { kind: None });

        // All lower-priority fallback queues have mixed-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 143, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 143, 0, 44, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 143, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 143, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 143, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 143, 5, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 143, 5, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 143, 5, 45, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 143, 0, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 143, 0, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 143, 0, 34, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 143, 0, 38, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 143, 0, 42, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 143, 0, 46, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 143, 5, 43);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(41));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=44.
        manager.record_qts_update_for_app_device(9, 144, 5, 42, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 5, 44, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 144, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 144, 0, 45, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 144, 5, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 33, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 5, 46, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 144, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 33, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 34, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 144, 0, 47, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 144, 5, 44);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(42));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=45.
        manager.record_qts_update_for_app_device(9, 145, 5, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 145, 5, 45, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 145, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 145, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 145, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 145, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 145, 0, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 145, 0, 46, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 145, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 145, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 145, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 145, 5, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 145, 5, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 145, 5, 47, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 145, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 145, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 145, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 145, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 145, 0, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 145, 0, 48, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 145, 5, 45);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(43));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=46.
        manager.record_qts_update_for_app_device(9, 146, 5, 44, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 146, 5, 46, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 146, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 146, 0, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 146, 0, 35, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 146, 0, 39, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 146, 0, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 146, 0, 47, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 146, 5, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 146, 5, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 146, 5, 36, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 146, 5, 40, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 146, 5, 44, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 146, 5, 48, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 146, 0, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 146, 0, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 146, 0, 37, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 146, 0, 41, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 146, 0, 45, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 146, 0, 49, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 146, 5, 46);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(44));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=47.
        manager.record_qts_update_for_app_device(9, 147, 5, 45, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 5, 47, UkUpdate { kind: None });

        // All lower-priority fallback queues have mixed-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 147, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 33, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 34, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 147, 0, 48, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 147, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 147, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 147, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 147, 5, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 147, 5, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 147, 5, 49, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 147, 0, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 147, 0, 34, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 147, 0, 39, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 147, 0, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 147, 0, 47, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 147, 0, 50, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 147, 5, 47);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(45));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_two(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=48.
        manager.record_qts_update_for_app_device(9, 148, 5, 46, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 148, 5, 48, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=36 {
            manager.record_qts_update_for_app_device(9, 148, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 148, 0, 49, UkUpdate { kind: None });

        for qts in 1..=37 {
            manager.record_qts_update_for_app_device(0, 148, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 148, 5, 50, UkUpdate { kind: None });

        for qts in 1..=38 {
            manager.record_qts_update_for_app_device(0, 148, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 148, 0, 51, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 148, 5, 48);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(46));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_two(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=49.
        manager.record_qts_update_for_app_device(9, 149, 5, 47, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 149, 5, 49, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 149, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 149, 0, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 149, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 149, 0, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 149, 0, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 149, 0, 50, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 149, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 149, 5, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 149, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 149, 5, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 149, 5, 33, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 149, 5, 51, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 149, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 149, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 149, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 149, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 149, 0, 34, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 149, 0, 52, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 149, 5, 49);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(47));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_two(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=50.
        manager.record_qts_update_for_app_device(9, 150, 5, 48, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 150, 5, 50, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 150, 0, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 150, 0, 34, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 150, 0, 39, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 150, 0, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 150, 0, 47, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 150, 0, 51, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 150, 5, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 150, 5, 35, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 150, 5, 40, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 150, 5, 44, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 150, 5, 48, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 150, 5, 52, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 150, 0, 33, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 150, 0, 36, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 150, 0, 41, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 150, 0, 45, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 150, 0, 49, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 150, 0, 53, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 150, 5, 50);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(48));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_two(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=51.
        manager.record_qts_update_for_app_device(9, 151, 5, 49, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 151, 5, 51, UkUpdate { kind: None });

        // All lower-priority fallback queues have mixed-pattern newer tails but should not be selected.
        for qts in 1..=39 {
            manager.record_qts_update_for_app_device(9, 151, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 151, 0, 52, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 151, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 151, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 151, 5, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 151, 5, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 151, 5, 36, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 151, 5, 53, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 151, 0, 40, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 151, 0, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 151, 0, 47, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 151, 0, 50, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 151, 0, 54, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 151, 5, 51);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(49));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_three(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=52.
        manager.record_qts_update_for_app_device(9, 152, 5, 50, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 152, 5, 52, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=40 {
            manager.record_qts_update_for_app_device(9, 152, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 152, 0, 53, UkUpdate { kind: None });

        for qts in 1..=41 {
            manager.record_qts_update_for_app_device(0, 152, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 152, 5, 54, UkUpdate { kind: None });

        for qts in 1..=42 {
            manager.record_qts_update_for_app_device(0, 152, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 152, 0, 55, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 152, 5, 52);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(50));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_three(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=53.
        manager.record_qts_update_for_app_device(9, 153, 5, 51, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 153, 5, 53, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 153, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 153, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 153, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 153, 0, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 153, 0, 39, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 153, 0, 54, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 153, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 153, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 153, 5, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 153, 5, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 153, 5, 40, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 153, 5, 55, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 153, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 153, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 153, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 153, 0, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 153, 0, 41, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 153, 0, 56, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 153, 5, 53);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(51));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_three(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=54.
        manager.record_qts_update_for_app_device(9, 154, 5, 52, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 154, 5, 54, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 154, 0, 35, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 154, 0, 39, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 154, 0, 44, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 154, 0, 48, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 154, 0, 52, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 154, 0, 55, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 154, 5, 36, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 154, 5, 40, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 154, 5, 45, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 154, 5, 49, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 154, 5, 53, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 154, 5, 56, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 154, 0, 37, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 154, 0, 41, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 154, 0, 46, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 154, 0, 50, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 154, 0, 54, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 154, 0, 57, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 154, 5, 54);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(52));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_three(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=55.
        manager.record_qts_update_for_app_device(9, 155, 5, 53, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 155, 5, 55, UkUpdate { kind: None });

        // All lower-priority fallback queues have mixed-pattern newer tails but should not be selected.
        for qts in 1..=43 {
            manager.record_qts_update_for_app_device(9, 155, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 155, 0, 56, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 155, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 155, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 155, 5, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 155, 5, 35, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 155, 5, 44, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 155, 5, 57, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 155, 0, 45, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 155, 0, 48, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 155, 0, 52, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 155, 0, 55, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 155, 0, 58, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 155, 5, 55);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(53));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_four(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=56.
        manager.record_qts_update_for_app_device(9, 156, 5, 54, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 156, 5, 56, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=44 {
            manager.record_qts_update_for_app_device(9, 156, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 156, 0, 57, UkUpdate { kind: None });

        for qts in 1..=45 {
            manager.record_qts_update_for_app_device(0, 156, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 156, 5, 58, UkUpdate { kind: None });

        for qts in 1..=46 {
            manager.record_qts_update_for_app_device(0, 156, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 156, 0, 59, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 156, 5, 56);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(54));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_four(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=57.
        manager.record_qts_update_for_app_device(9, 157, 5, 55, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 157, 5, 57, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 157, 0, 1, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 157, 0, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 157, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 157, 0, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 157, 0, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 157, 0, 58, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 157, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 157, 5, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 157, 5, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 157, 5, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 157, 5, 44, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 157, 5, 59, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 157, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 157, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 157, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 157, 0, 33, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 157, 0, 45, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 157, 0, 60, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 157, 5, 57);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(55));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_four(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=58.
        manager.record_qts_update_for_app_device(9, 158, 5, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 158, 5, 58, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 158, 0, 39, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 158, 0, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 158, 0, 48, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 158, 0, 52, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 158, 0, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 158, 0, 59, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 158, 5, 40, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 158, 5, 44, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 158, 5, 49, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 158, 5, 53, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 158, 5, 57, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 158, 5, 60, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 158, 0, 41, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 158, 0, 45, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 158, 0, 50, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 158, 0, 54, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 158, 0, 58, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 158, 0, 61, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 158, 5, 58);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(56));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_four(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=59.
        manager.record_qts_update_for_app_device(9, 159, 5, 57, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 159, 5, 59, UkUpdate { kind: None });

        // All lower-priority fallback queues have mixed-pattern newer tails but should not be selected.
        for qts in 1..=47 {
            manager.record_qts_update_for_app_device(9, 159, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 159, 0, 60, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 159, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 159, 5, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 159, 5, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 159, 5, 38, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 159, 5, 48, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 159, 5, 61, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 159, 0, 49, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 159, 0, 52, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 159, 0, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 159, 0, 59, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 159, 0, 62, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 159, 5, 59);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(57));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_five(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=60.
        manager.record_qts_update_for_app_device(9, 160, 5, 58, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 160, 5, 60, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=48 {
            manager.record_qts_update_for_app_device(9, 160, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 160, 0, 61, UkUpdate { kind: None });

        for qts in 1..=49 {
            manager.record_qts_update_for_app_device(0, 160, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 160, 5, 62, UkUpdate { kind: None });

        for qts in 1..=50 {
            manager.record_qts_update_for_app_device(0, 160, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 160, 0, 63, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 160, 5, 60);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(58));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_five(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=61.
        manager.record_qts_update_for_app_device(9, 161, 5, 59, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 161, 5, 61, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 161, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 161, 0, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 161, 0, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 161, 0, 35, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 161, 0, 48, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 161, 0, 62, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 161, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 161, 5, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 161, 5, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 161, 5, 36, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 161, 5, 49, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 161, 5, 63, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 161, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 161, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 161, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 161, 0, 37, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 161, 0, 50, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 161, 0, 64, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 161, 5, 61);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(59));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_five(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=62.
        manager.record_qts_update_for_app_device(9, 162, 5, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 162, 5, 62, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 162, 0, 40, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 162, 0, 44, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 162, 0, 49, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 162, 0, 53, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 162, 0, 57, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 162, 0, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 162, 0, 63, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 162, 5, 41, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 162, 5, 45, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 162, 5, 50, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 162, 5, 54, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 162, 5, 58, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 162, 5, 61, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 162, 5, 64, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 162, 0, 42, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 162, 0, 46, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 162, 0, 51, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 162, 0, 55, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 162, 0, 59, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 162, 0, 62, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 162, 0, 65, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 162, 5, 62);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(60));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_five(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=63.
        manager.record_qts_update_for_app_device(9, 163, 5, 61, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 163, 5, 63, UkUpdate { kind: None });

        // All lower-priority fallback queues have mixed-pattern newer tails but should not be selected.
        for qts in 1..=51 {
            manager.record_qts_update_for_app_device(9, 163, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 163, 0, 64, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 163, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 163, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 163, 5, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 163, 5, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 163, 5, 52, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 163, 5, 65, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 163, 0, 53, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 163, 0, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 163, 0, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 163, 0, 63, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 163, 0, 66, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 163, 5, 63);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(61));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_six(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=64.
        manager.record_qts_update_for_app_device(9, 164, 5, 62, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 164, 5, 64, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=52 {
            manager.record_qts_update_for_app_device(9, 164, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 164, 0, 65, UkUpdate { kind: None });

        for qts in 1..=53 {
            manager.record_qts_update_for_app_device(0, 164, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 164, 5, 66, UkUpdate { kind: None });

        for qts in 1..=54 {
            manager.record_qts_update_for_app_device(0, 164, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 164, 0, 67, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 164, 5, 64);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(62));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_six(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=65.
        manager.record_qts_update_for_app_device(9, 165, 5, 63, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 165, 5, 65, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 165, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 165, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 165, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 165, 0, 38, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 165, 0, 52, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 165, 0, 66, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 165, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 165, 5, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 165, 5, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 165, 5, 39, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 165, 5, 53, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 165, 5, 67, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 165, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 165, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 165, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 165, 0, 40, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 165, 0, 54, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 165, 0, 68, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 165, 5, 65);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(63));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_six(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=66.
        manager.record_qts_update_for_app_device(9, 166, 5, 64, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 166, 5, 66, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 166, 0, 41, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 166, 0, 45, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 166, 0, 50, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 166, 0, 54, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 166, 0, 58, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 166, 0, 61, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 166, 0, 64, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 166, 0, 67, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 166, 5, 42, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 166, 5, 46, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 166, 5, 51, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 166, 5, 55, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 166, 5, 59, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 166, 5, 62, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 166, 5, 65, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 166, 5, 68, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 166, 0, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 166, 0, 47, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 166, 0, 52, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 166, 0, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 166, 0, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 166, 0, 63, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 166, 0, 66, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 166, 0, 69, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 166, 5, 66);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(64));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_six(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=67.
        manager.record_qts_update_for_app_device(9, 167, 5, 65, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 167, 5, 67, UkUpdate { kind: None });

        // All lower-priority fallback queues have mixed-pattern newer tails but should not be selected.
        for qts in 1..=55 {
            manager.record_qts_update_for_app_device(9, 167, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 167, 0, 68, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 167, 5, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 167, 5, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 167, 5, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 167, 5, 47, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 167, 5, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 167, 5, 69, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 167, 0, 57, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 167, 0, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 167, 0, 64, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 167, 0, 67, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 167, 0, 70, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 167, 5, 67);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(65));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_seven(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=68.
        manager.record_qts_update_for_app_device(9, 168, 5, 66, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 168, 5, 68, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=56 {
            manager.record_qts_update_for_app_device(9, 168, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 168, 0, 69, UkUpdate { kind: None });

        for qts in 1..=57 {
            manager.record_qts_update_for_app_device(0, 168, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 168, 5, 70, UkUpdate { kind: None });

        for qts in 1..=58 {
            manager.record_qts_update_for_app_device(0, 168, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 168, 0, 71, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 168, 5, 68);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(66));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_seven(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=69.
        manager.record_qts_update_for_app_device(9, 169, 5, 67, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 169, 5, 69, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 169, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 169, 0, 14, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 169, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 169, 0, 41, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 169, 0, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 169, 0, 70, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 169, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 169, 5, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 169, 5, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 169, 5, 42, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 169, 5, 57, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 169, 5, 71, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 169, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 169, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 169, 0, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 169, 0, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 169, 0, 58, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 169, 0, 72, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 169, 5, 69);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(67));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_seven(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=70.
        manager.record_qts_update_for_app_device(9, 170, 5, 68, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 170, 5, 70, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 170, 0, 42, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 170, 0, 46, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 170, 0, 51, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 170, 0, 55, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 170, 0, 59, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 170, 0, 62, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 170, 0, 65, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 170, 0, 68, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 170, 0, 71, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 170, 5, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 170, 5, 47, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 170, 5, 52, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 170, 5, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 170, 5, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 170, 5, 63, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 170, 5, 66, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 170, 5, 69, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 170, 5, 72, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 170, 0, 44, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 170, 0, 48, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 170, 0, 53, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 170, 0, 57, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 170, 0, 61, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 170, 0, 64, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 170, 0, 67, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 170, 0, 70, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 170, 0, 73, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 170, 5, 70);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(68));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_seven(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=71.
        manager.record_qts_update_for_app_device(9, 171, 5, 69, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 171, 5, 71, UkUpdate { kind: None });

        // All lower-priority fallback queues have mixed-pattern newer tails but should not be selected.
        for qts in 1..=59 {
            manager.record_qts_update_for_app_device(9, 171, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 171, 0, 72, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 171, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 171, 5, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 171, 5, 35, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 171, 5, 51, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 171, 5, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 171, 5, 73, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 171, 0, 61, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 171, 0, 64, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 171, 0, 68, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 171, 0, 71, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 171, 0, 74, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 171, 5, 71);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(69));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_eight(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=72.
        manager.record_qts_update_for_app_device(9, 172, 5, 70, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 172, 5, 72, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=60 {
            manager.record_qts_update_for_app_device(9, 172, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 172, 0, 73, UkUpdate { kind: None });

        for qts in 1..=61 {
            manager.record_qts_update_for_app_device(0, 172, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 172, 5, 74, UkUpdate { kind: None });

        for qts in 1..=62 {
            manager.record_qts_update_for_app_device(0, 172, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 172, 0, 75, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 172, 5, 72);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(70));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_eight(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=73.
        manager.record_qts_update_for_app_device(9, 173, 5, 71, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 173, 5, 73, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 173, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 173, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 173, 0, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 173, 0, 44, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 173, 0, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 173, 0, 74, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 173, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 173, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 173, 5, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 173, 5, 45, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 173, 5, 61, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 173, 5, 75, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 173, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 173, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 173, 0, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 173, 0, 46, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 173, 0, 62, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 173, 0, 76, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 173, 5, 73);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(71));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_eight(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=74.
        manager.record_qts_update_for_app_device(9, 174, 5, 72, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 174, 5, 74, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 174, 0, 47, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 174, 0, 51, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 174, 0, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 174, 0, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 174, 0, 64, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 174, 0, 67, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 174, 0, 70, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 174, 0, 73, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 174, 0, 76, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 174, 5, 48, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 174, 5, 52, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 174, 5, 57, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 174, 5, 61, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 174, 5, 65, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 174, 5, 68, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 174, 5, 71, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 174, 5, 74, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 174, 5, 77, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 174, 0, 49, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 174, 0, 53, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 174, 0, 58, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 174, 0, 62, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 174, 0, 66, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 174, 0, 69, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 174, 0, 72, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 174, 0, 75, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 174, 0, 78, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 174, 5, 74);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(72));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_eight(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=75.
        manager.record_qts_update_for_app_device(9, 175, 5, 73, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 175, 5, 75, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=63 {
            manager.record_qts_update_for_app_device(9, 175, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 175, 0, 76, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 175, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 175, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 175, 5, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 175, 5, 47, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 175, 5, 63, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 175, 5, 77, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 175, 0, 50, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 175, 0, 54, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 175, 0, 59, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 175, 0, 63, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 175, 0, 67, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 175, 0, 70, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 175, 0, 73, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 175, 0, 76, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 175, 0, 79, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 175, 5, 75);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(73));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_nine(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=76.
        manager.record_qts_update_for_app_device(9, 176, 5, 74, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 176, 5, 76, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=64 {
            manager.record_qts_update_for_app_device(9, 176, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 176, 0, 77, UkUpdate { kind: None });

        for qts in 1..=65 {
            manager.record_qts_update_for_app_device(0, 176, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 176, 5, 78, UkUpdate { kind: None });

        for qts in 1..=66 {
            manager.record_qts_update_for_app_device(0, 176, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 176, 0, 79, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 176, 5, 76);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(74));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_nine(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=77.
        manager.record_qts_update_for_app_device(9, 177, 5, 75, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 177, 5, 77, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 177, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 177, 0, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 177, 0, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 177, 0, 47, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 177, 0, 64, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 177, 0, 78, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 177, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 177, 5, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 177, 5, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 177, 5, 48, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 177, 5, 65, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 177, 5, 79, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 177, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 177, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 177, 0, 33, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 177, 0, 49, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 177, 0, 66, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 177, 0, 80, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 177, 5, 77);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(75));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_nine(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=78.
        manager.record_qts_update_for_app_device(9, 178, 5, 76, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 178, 5, 78, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 178, 0, 51, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 178, 0, 55, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 178, 0, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 178, 0, 64, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 178, 0, 68, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 178, 0, 71, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 178, 0, 74, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 178, 0, 77, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 178, 0, 80, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 178, 5, 52, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 178, 5, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 178, 5, 61, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 178, 5, 65, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 178, 5, 69, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 178, 5, 72, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 178, 5, 75, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 178, 5, 78, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 178, 5, 81, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 178, 0, 53, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 178, 0, 57, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 178, 0, 62, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 178, 0, 66, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 178, 0, 70, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 178, 0, 73, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 178, 0, 76, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 178, 0, 79, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 178, 0, 82, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 178, 5, 78);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(76));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_nine(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=79.
        manager.record_qts_update_for_app_device(9, 179, 5, 77, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 179, 5, 79, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=67 {
            manager.record_qts_update_for_app_device(9, 179, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 179, 0, 80, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 179, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 179, 5, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 179, 5, 35, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 179, 5, 53, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 179, 5, 67, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 179, 5, 81, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 179, 0, 54, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 179, 0, 58, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 179, 0, 63, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 179, 0, 67, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 179, 0, 71, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 179, 0, 74, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 179, 0, 77, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 179, 0, 80, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 179, 0, 83, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 179, 5, 79);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(77));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_ten(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=80.
        manager.record_qts_update_for_app_device(9, 180, 5, 78, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 180, 5, 80, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=68 {
            manager.record_qts_update_for_app_device(9, 180, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 180, 0, 81, UkUpdate { kind: None });

        for qts in 1..=69 {
            manager.record_qts_update_for_app_device(0, 180, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 180, 5, 82, UkUpdate { kind: None });

        for qts in 1..=70 {
            manager.record_qts_update_for_app_device(0, 180, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 180, 0, 83, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 180, 5, 80);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(78));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_ten(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=81.
        manager.record_qts_update_for_app_device(9, 181, 5, 79, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 181, 5, 81, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 181, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 181, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 181, 0, 33, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 181, 0, 50, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 181, 0, 68, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 181, 0, 82, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 181, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 181, 5, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 181, 5, 34, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 181, 5, 51, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 181, 5, 69, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 181, 5, 83, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 181, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 181, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 181, 0, 35, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 181, 0, 52, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 181, 0, 70, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 181, 0, 84, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 181, 5, 81);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(79));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_ten(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=82.
        manager.record_qts_update_for_app_device(9, 182, 5, 80, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 182, 5, 82, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 182, 0, 55, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 182, 0, 59, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 182, 0, 64, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 182, 0, 68, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 182, 0, 72, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 182, 0, 75, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 182, 0, 78, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 182, 0, 81, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 182, 0, 84, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 182, 5, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 182, 5, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 182, 5, 65, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 182, 5, 69, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 182, 5, 73, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 182, 5, 76, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 182, 5, 79, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 182, 5, 82, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 182, 5, 85, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 182, 0, 57, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 182, 0, 61, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 182, 0, 66, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 182, 0, 70, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 182, 0, 74, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 182, 0, 77, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 182, 0, 80, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 182, 0, 83, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 182, 0, 86, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 182, 5, 82);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(80));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_ten(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=83.
        manager.record_qts_update_for_app_device(9, 183, 5, 81, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 183, 5, 83, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=71 {
            manager.record_qts_update_for_app_device(9, 183, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 183, 0, 84, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 183, 5, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 183, 5, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 183, 5, 37, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 183, 5, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 183, 5, 71, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 183, 5, 85, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 183, 0, 58, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 183, 0, 62, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 183, 0, 67, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 183, 0, 71, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 183, 0, 75, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 183, 0, 78, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 183, 0, 81, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 183, 0, 84, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 183, 0, 87, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 183, 5, 83);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(81));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_eleven(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=84.
        manager.record_qts_update_for_app_device(9, 184, 5, 82, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 184, 5, 84, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=72 {
            manager.record_qts_update_for_app_device(9, 184, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 184, 0, 85, UkUpdate { kind: None });

        for qts in 1..=73 {
            manager.record_qts_update_for_app_device(0, 184, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 184, 5, 86, UkUpdate { kind: None });

        for qts in 1..=74 {
            manager.record_qts_update_for_app_device(0, 184, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 184, 0, 87, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 184, 5, 84);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(82));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_eleven(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=85.
        manager.record_qts_update_for_app_device(9, 185, 5, 83, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 185, 5, 85, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 185, 0, 2, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 185, 0, 18, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 185, 0, 35, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 185, 0, 53, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 185, 0, 72, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 185, 0, 86, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 185, 5, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 185, 5, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 185, 5, 36, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 185, 5, 54, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 185, 5, 73, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 185, 5, 87, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 185, 0, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 185, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 185, 0, 37, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 185, 0, 55, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 185, 0, 74, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 185, 0, 88, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 185, 5, 85);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(83));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_eleven(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=86.
        manager.record_qts_update_for_app_device(9, 186, 5, 84, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 186, 5, 86, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 186, 0, 59, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 186, 0, 63, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 186, 0, 68, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 186, 0, 72, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 186, 0, 76, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 186, 0, 79, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 186, 0, 82, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 186, 0, 85, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 186, 0, 88, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 186, 5, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 186, 5, 64, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 186, 5, 69, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 186, 5, 73, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 186, 5, 77, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 186, 5, 80, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 186, 5, 83, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 186, 5, 86, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 186, 5, 89, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 186, 0, 61, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 186, 0, 65, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 186, 0, 70, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 186, 0, 74, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 186, 0, 78, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 186, 0, 81, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 186, 0, 84, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 186, 0, 87, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 186, 0, 90, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 186, 5, 86);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(84));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_eleven(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=87.
        manager.record_qts_update_for_app_device(9, 187, 5, 85, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 187, 5, 87, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=75 {
            manager.record_qts_update_for_app_device(9, 187, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 187, 0, 88, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 187, 5, 6, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 187, 5, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 187, 5, 41, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 187, 5, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 187, 5, 75, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 187, 5, 89, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 187, 0, 62, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 187, 0, 66, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 187, 0, 71, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 187, 0, 75, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 187, 0, 79, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 187, 0, 82, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 187, 0, 85, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 187, 0, 88, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 187, 0, 91, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 187, 5, 87);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(85));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_twelve(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=88.
        manager.record_qts_update_for_app_device(9, 188, 5, 86, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 188, 5, 88, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=76 {
            manager.record_qts_update_for_app_device(9, 188, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 188, 0, 89, UkUpdate { kind: None });

        for qts in 1..=77 {
            manager.record_qts_update_for_app_device(0, 188, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 188, 5, 90, UkUpdate { kind: None });

        for qts in 1..=78 {
            manager.record_qts_update_for_app_device(0, 188, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 188, 0, 91, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 188, 5, 88);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(86));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_twelve(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=89.
        manager.record_qts_update_for_app_device(9, 189, 5, 87, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 189, 5, 89, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 189, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 189, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 189, 0, 36, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 189, 0, 54, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 189, 0, 73, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 189, 0, 90, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 189, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 189, 5, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 189, 5, 37, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 189, 5, 55, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 189, 5, 74, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 189, 5, 91, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 189, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 189, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 189, 0, 38, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 189, 0, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 189, 0, 75, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 189, 0, 92, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 189, 5, 89);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(87));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_twelve(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=90.
        manager.record_qts_update_for_app_device(9, 190, 5, 88, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 190, 5, 90, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 190, 0, 63, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 190, 0, 67, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 190, 0, 72, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 190, 0, 76, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 190, 0, 80, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 190, 0, 83, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 190, 0, 86, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 190, 0, 89, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 190, 0, 92, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 190, 5, 64, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 190, 5, 68, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 190, 5, 73, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 190, 5, 77, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 190, 5, 81, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 190, 5, 84, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 190, 5, 87, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 190, 5, 90, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 190, 5, 93, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 190, 0, 65, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 190, 0, 69, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 190, 0, 74, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 190, 0, 78, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 190, 0, 82, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 190, 0, 85, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 190, 0, 88, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 190, 0, 91, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 190, 0, 94, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 190, 5, 90);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(88));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_twelve(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=91.
        manager.record_qts_update_for_app_device(9, 191, 5, 89, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 191, 5, 91, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=79 {
            manager.record_qts_update_for_app_device(9, 191, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 191, 0, 92, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 191, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 191, 5, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 191, 5, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 191, 5, 62, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 191, 5, 79, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 191, 5, 93, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 191, 0, 66, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 191, 0, 70, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 191, 0, 75, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 191, 0, 79, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 191, 0, 83, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 191, 0, 86, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 191, 0, 89, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 191, 0, 92, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 191, 0, 95, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 191, 5, 91);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(89));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_thirteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=92.
        manager.record_qts_update_for_app_device(9, 192, 5, 90, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 192, 5, 92, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=80 {
            manager.record_qts_update_for_app_device(9, 192, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 192, 0, 93, UkUpdate { kind: None });

        for qts in 1..=81 {
            manager.record_qts_update_for_app_device(0, 192, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 192, 5, 94, UkUpdate { kind: None });

        for qts in 1..=82 {
            manager.record_qts_update_for_app_device(0, 192, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 192, 0, 95, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 192, 5, 92);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(90));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_thirteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=93.
        manager.record_qts_update_for_app_device(9, 193, 5, 91, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 193, 5, 93, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 193, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 193, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 193, 0, 36, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 193, 0, 54, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 193, 0, 73, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 193, 0, 94, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 193, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 193, 5, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 193, 5, 37, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 193, 5, 55, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 193, 5, 74, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 193, 5, 95, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 193, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 193, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 193, 0, 38, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 193, 0, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 193, 0, 75, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 193, 0, 96, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 193, 5, 93);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(91));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_thirteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=94.
        manager.record_qts_update_for_app_device(9, 194, 5, 92, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 194, 5, 94, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 194, 0, 67, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 194, 0, 71, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 194, 0, 76, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 194, 0, 80, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 194, 0, 84, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 194, 0, 87, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 194, 0, 90, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 194, 0, 93, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 194, 0, 96, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 194, 5, 68, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 194, 5, 72, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 194, 5, 77, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 194, 5, 81, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 194, 5, 85, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 194, 5, 88, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 194, 5, 91, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 194, 5, 94, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 194, 5, 97, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 194, 0, 69, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 194, 0, 73, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 194, 0, 78, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 194, 0, 82, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 194, 0, 86, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 194, 0, 89, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 194, 0, 92, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 194, 0, 95, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 194, 0, 98, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 194, 5, 94);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(92));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_thirteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=95.
        manager.record_qts_update_for_app_device(9, 195, 5, 93, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 195, 5, 95, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=83 {
            manager.record_qts_update_for_app_device(9, 195, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 195, 0, 96, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 195, 5, 10, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 195, 5, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 195, 5, 45, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 195, 5, 64, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 195, 5, 83, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 195, 5, 97, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 195, 0, 70, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 195, 0, 74, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 195, 0, 79, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 195, 0, 83, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 195, 0, 87, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 195, 0, 90, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 195, 0, 93, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 195, 0, 96, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 195, 0, 99, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 195, 5, 95);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(93));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_fourteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=96.
        manager.record_qts_update_for_app_device(9, 196, 5, 94, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 196, 5, 96, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=84 {
            manager.record_qts_update_for_app_device(9, 196, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 196, 0, 97, UkUpdate { kind: None });

        for qts in 1..=85 {
            manager.record_qts_update_for_app_device(0, 196, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 196, 5, 98, UkUpdate { kind: None });

        for qts in 1..=86 {
            manager.record_qts_update_for_app_device(0, 196, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 196, 0, 99, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 196, 5, 96);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(94));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_fourteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=97.
        manager.record_qts_update_for_app_device(9, 197, 5, 95, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 197, 5, 97, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 197, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 197, 0, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 197, 0, 37, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 197, 0, 55, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 197, 0, 74, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 197, 0, 98, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 197, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 197, 5, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 197, 5, 38, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 197, 5, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 197, 5, 75, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 197, 5, 99, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 197, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 197, 0, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 197, 0, 39, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 197, 0, 57, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 197, 0, 76, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 197, 0, 100, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 197, 5, 97);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(95));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_fourteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=98.
        manager.record_qts_update_for_app_device(9, 198, 5, 96, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 198, 5, 98, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 198, 0, 69, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 198, 0, 73, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 198, 0, 78, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 198, 0, 82, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 198, 0, 86, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 198, 0, 89, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 198, 0, 92, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 198, 0, 95, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 198, 0, 100, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 198, 5, 70, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 198, 5, 74, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 198, 5, 79, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 198, 5, 83, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 198, 5, 87, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 198, 5, 90, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 198, 5, 93, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 198, 5, 96, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 198, 5, 101, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 198, 0, 71, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 198, 0, 75, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 198, 0, 80, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 198, 0, 84, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 198, 0, 88, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 198, 0, 91, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 198, 0, 94, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 198, 0, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 198, 0, 102, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 198, 5, 98);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(96));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_fourteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=99.
        manager.record_qts_update_for_app_device(9, 199, 5, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 199, 5, 99, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=87 {
            manager.record_qts_update_for_app_device(9, 199, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 199, 0, 100, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 199, 5, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 199, 5, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 199, 5, 48, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 199, 5, 67, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 199, 5, 86, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 199, 5, 101, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 199, 0, 72, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 199, 0, 76, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 199, 0, 81, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 199, 0, 85, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 199, 0, 89, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 199, 0, 92, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 199, 0, 95, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 199, 0, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 199, 0, 102, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 199, 5, 99);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(97));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_fifteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=100.
        manager.record_qts_update_for_app_device(9, 200, 5, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 200, 5, 100, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=88 {
            manager.record_qts_update_for_app_device(9, 200, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 200, 0, 101, UkUpdate { kind: None });

        for qts in 1..=89 {
            manager.record_qts_update_for_app_device(0, 200, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 200, 5, 102, UkUpdate { kind: None });

        for qts in 1..=90 {
            manager.record_qts_update_for_app_device(0, 200, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 200, 0, 103, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 200, 5, 100);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(98));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_fifteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=101.
        manager.record_qts_update_for_app_device(9, 201, 5, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 201, 5, 101, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 201, 0, 3, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 201, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 201, 0, 38, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 201, 0, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 201, 0, 75, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 201, 0, 102, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 201, 5, 4, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 201, 5, 22, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 201, 5, 39, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 201, 5, 57, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 201, 5, 76, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 201, 5, 103, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 201, 0, 5, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 201, 0, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 201, 0, 40, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 201, 0, 58, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 201, 0, 77, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 201, 0, 104, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 201, 5, 101);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(99));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_fifteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=102.
        manager.record_qts_update_for_app_device(9, 202, 5, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 202, 5, 102, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 202, 0, 71, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 202, 0, 75, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 202, 0, 80, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 202, 0, 84, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 202, 0, 88, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 202, 0, 91, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 202, 0, 94, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 202, 0, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 202, 0, 102, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 202, 5, 72, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 202, 5, 76, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 202, 5, 81, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 202, 5, 85, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 202, 5, 89, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 202, 5, 92, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 202, 5, 95, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 202, 5, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 202, 5, 103, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 202, 0, 73, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 202, 0, 77, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 202, 0, 82, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 202, 0, 86, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 202, 0, 90, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 202, 0, 93, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 202, 0, 96, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 202, 0, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 202, 0, 104, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 202, 5, 102);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(100));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_fifteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=103.
        manager.record_qts_update_for_app_device(9, 203, 5, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 203, 5, 103, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=89 {
            manager.record_qts_update_for_app_device(9, 203, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 203, 0, 104, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 203, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 203, 5, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 203, 5, 50, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 203, 5, 69, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 203, 5, 88, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 203, 5, 105, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 203, 0, 74, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 203, 0, 78, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 203, 0, 83, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 203, 0, 87, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 203, 0, 91, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 203, 0, 94, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 203, 0, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 203, 0, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 203, 0, 106, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 203, 5, 103);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(101));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_sixteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=104.
        manager.record_qts_update_for_app_device(9, 204, 5, 102, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 204, 5, 104, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=92 {
            manager.record_qts_update_for_app_device(9, 204, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 204, 0, 105, UkUpdate { kind: None });

        for qts in 1..=93 {
            manager.record_qts_update_for_app_device(0, 204, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 204, 5, 106, UkUpdate { kind: None });

        for qts in 1..=94 {
            manager.record_qts_update_for_app_device(0, 204, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 204, 0, 107, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 204, 5, 104);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(102));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_sixteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=105.
        manager.record_qts_update_for_app_device(9, 205, 5, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 205, 5, 105, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 205, 0, 7, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 205, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 205, 0, 42, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 205, 0, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 205, 0, 79, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 205, 0, 106, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 205, 5, 8, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 205, 5, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 205, 5, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 205, 5, 61, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 205, 5, 80, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 205, 5, 107, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 205, 0, 9, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 205, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 205, 0, 44, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 205, 0, 62, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 205, 0, 81, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 205, 0, 108, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 205, 5, 105);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(103));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_sixteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=106.
        manager.record_qts_update_for_app_device(9, 206, 5, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 206, 5, 106, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 206, 0, 75, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 206, 0, 79, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 206, 0, 84, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 206, 0, 88, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 206, 0, 92, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 206, 0, 95, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 206, 0, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 206, 0, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 206, 0, 106, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 206, 5, 76, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 206, 5, 80, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 206, 5, 85, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 206, 5, 89, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 206, 5, 93, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 206, 5, 96, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 206, 5, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 206, 5, 102, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 206, 5, 107, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 206, 0, 77, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 206, 0, 81, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 206, 0, 86, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 206, 0, 90, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 206, 0, 94, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 206, 0, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 206, 0, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 206, 0, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 206, 0, 108, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 206, 5, 106);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(104));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_sixteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=107.
        manager.record_qts_update_for_app_device(9, 207, 5, 105, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 207, 5, 107, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=93 {
            manager.record_qts_update_for_app_device(9, 207, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 207, 0, 108, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 207, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 207, 5, 35, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 207, 5, 54, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 207, 5, 73, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 207, 5, 92, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 207, 5, 109, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 207, 0, 78, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 207, 0, 82, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 207, 0, 87, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 207, 0, 91, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 207, 0, 95, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 207, 0, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 207, 0, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 207, 0, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 207, 0, 110, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 207, 5, 107);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(105));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_seventeen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=108.
        manager.record_qts_update_for_app_device(9, 208, 5, 106, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 208, 5, 108, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=96 {
            manager.record_qts_update_for_app_device(9, 208, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 208, 0, 109, UkUpdate { kind: None });

        for qts in 1..=97 {
            manager.record_qts_update_for_app_device(0, 208, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 208, 5, 110, UkUpdate { kind: None });

        for qts in 1..=98 {
            manager.record_qts_update_for_app_device(0, 208, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 208, 0, 111, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 208, 5, 108);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(106));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_seventeen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=109.
        manager.record_qts_update_for_app_device(9, 209, 5, 107, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 209, 5, 109, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 209, 0, 11, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 209, 0, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 209, 0, 46, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 209, 0, 64, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 209, 0, 83, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 209, 0, 110, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 209, 5, 12, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 209, 5, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 209, 5, 47, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 209, 5, 65, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 209, 5, 84, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 209, 5, 111, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 209, 0, 13, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 209, 0, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 209, 0, 48, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 209, 0, 66, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 209, 0, 85, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 209, 0, 112, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 209, 5, 109);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(107));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_seventeen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=110.
        manager.record_qts_update_for_app_device(9, 210, 5, 108, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 210, 5, 110, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 210, 0, 79, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 210, 0, 83, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 210, 0, 88, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 210, 0, 92, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 210, 0, 96, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 210, 0, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 210, 0, 102, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 210, 0, 105, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 210, 0, 111, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 210, 5, 80, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 210, 5, 84, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 210, 5, 89, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 210, 5, 93, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 210, 5, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 210, 5, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 210, 5, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 210, 5, 106, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 210, 5, 112, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 210, 0, 81, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 210, 0, 85, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 210, 0, 90, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 210, 0, 94, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 210, 0, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 210, 0, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 210, 0, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 210, 0, 107, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 210, 0, 113, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 210, 5, 110);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(108));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_seventeen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=111.
        manager.record_qts_update_for_app_device(9, 211, 5, 109, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 211, 5, 111, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=97 {
            manager.record_qts_update_for_app_device(9, 211, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 211, 0, 112, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 211, 5, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 211, 5, 39, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 211, 5, 58, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 211, 5, 77, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 211, 5, 96, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 211, 5, 113, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 211, 0, 82, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 211, 0, 86, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 211, 0, 91, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 211, 0, 95, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 211, 0, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 211, 0, 102, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 211, 0, 105, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 211, 0, 108, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 211, 0, 114, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 211, 5, 111);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(109));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_eighteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=112.
        manager.record_qts_update_for_app_device(9, 212, 5, 110, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 212, 5, 112, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=100 {
            manager.record_qts_update_for_app_device(9, 212, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 212, 0, 113, UkUpdate { kind: None });

        for qts in 1..=101 {
            manager.record_qts_update_for_app_device(0, 212, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 212, 5, 114, UkUpdate { kind: None });

        for qts in 1..=102 {
            manager.record_qts_update_for_app_device(0, 212, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 212, 0, 115, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 212, 5, 112);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(110));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_eighteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=113.
        manager.record_qts_update_for_app_device(9, 213, 5, 111, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 213, 5, 113, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 213, 0, 15, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 213, 0, 33, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 213, 0, 50, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 213, 0, 68, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 213, 0, 87, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 213, 0, 114, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 213, 5, 16, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 213, 5, 34, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 213, 5, 51, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 213, 5, 69, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 213, 5, 88, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 213, 5, 115, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 213, 0, 17, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 213, 0, 35, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 213, 0, 52, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 213, 0, 70, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 213, 0, 89, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 213, 0, 116, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 213, 5, 113);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(111));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_eighteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=114.
        manager.record_qts_update_for_app_device(9, 214, 5, 112, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 214, 5, 114, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 214, 0, 83, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 214, 0, 87, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 214, 0, 92, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 214, 0, 96, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 214, 0, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 214, 0, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 214, 0, 106, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 214, 0, 109, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 214, 0, 115, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 214, 5, 84, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 214, 5, 88, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 214, 5, 93, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 214, 5, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 214, 5, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 214, 5, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 214, 5, 107, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 214, 5, 110, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 214, 5, 116, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 214, 0, 85, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 214, 0, 89, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 214, 0, 94, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 214, 0, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 214, 0, 102, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 214, 0, 105, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 214, 0, 108, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 214, 0, 111, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 214, 0, 117, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 214, 5, 114);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(112));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_eighteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=115.
        manager.record_qts_update_for_app_device(9, 215, 5, 113, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 215, 5, 115, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=101 {
            manager.record_qts_update_for_app_device(9, 215, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 215, 0, 116, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 215, 5, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 215, 5, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 215, 5, 62, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 215, 5, 81, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 215, 5, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 215, 5, 117, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 215, 0, 86, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 215, 0, 90, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 215, 0, 95, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 215, 0, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 215, 0, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 215, 0, 106, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 215, 0, 109, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 215, 0, 112, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 215, 0, 118, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 215, 5, 115);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(113));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_nineteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=116.
        manager.record_qts_update_for_app_device(9, 216, 5, 114, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 216, 5, 116, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=104 {
            manager.record_qts_update_for_app_device(9, 216, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 216, 0, 117, UkUpdate { kind: None });

        for qts in 1..=105 {
            manager.record_qts_update_for_app_device(0, 216, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 216, 5, 118, UkUpdate { kind: None });

        for qts in 1..=106 {
            manager.record_qts_update_for_app_device(0, 216, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 216, 0, 119, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 216, 5, 116);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(114));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_nineteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=117.
        manager.record_qts_update_for_app_device(9, 217, 5, 115, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 217, 5, 117, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 217, 0, 19, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 217, 0, 37, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 217, 0, 54, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 217, 0, 72, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 217, 0, 91, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 217, 0, 118, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 217, 5, 20, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 217, 5, 38, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 217, 5, 55, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 217, 5, 73, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 217, 5, 92, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 217, 5, 119, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 217, 0, 21, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 217, 0, 39, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 217, 0, 56, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 217, 0, 74, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 217, 0, 93, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 217, 0, 120, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 217, 5, 117);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(115));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_nineteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=118.
        manager.record_qts_update_for_app_device(9, 218, 5, 116, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 218, 5, 118, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 218, 0, 87, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 218, 0, 91, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 218, 0, 96, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 218, 0, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 218, 0, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 218, 0, 107, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 218, 0, 110, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 218, 0, 113, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 218, 0, 119, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 218, 5, 88, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 218, 5, 92, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 218, 5, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 218, 5, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 218, 5, 105, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 218, 5, 108, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 218, 5, 111, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 218, 5, 114, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 218, 5, 120, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 218, 0, 89, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 218, 0, 93, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 218, 0, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 218, 0, 102, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 218, 0, 106, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 218, 0, 109, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 218, 0, 112, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 218, 0, 115, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 218, 0, 121, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 218, 5, 118);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(116));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_nineteen(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=119.
        manager.record_qts_update_for_app_device(9, 219, 5, 117, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 219, 5, 119, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=105 {
            manager.record_qts_update_for_app_device(9, 219, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 219, 0, 120, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 219, 5, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 219, 5, 47, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 219, 5, 66, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 219, 5, 85, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 219, 5, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 219, 5, 121, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 219, 0, 90, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 219, 0, 94, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 219, 0, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 219, 0, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 219, 0, 107, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 219, 0, 110, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 219, 0, 113, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 219, 0, 116, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 219, 0, 122, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 219, 5, 119);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(117));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_twenty(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=120.
        manager.record_qts_update_for_app_device(9, 220, 5, 118, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 220, 5, 120, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=106 {
            manager.record_qts_update_for_app_device(9, 220, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 220, 0, 121, UkUpdate { kind: None });

        for qts in 1..=107 {
            manager.record_qts_update_for_app_device(0, 220, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 220, 5, 122, UkUpdate { kind: None });

        for qts in 1..=108 {
            manager.record_qts_update_for_app_device(0, 220, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 220, 0, 123, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 220, 5, 120);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(118));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_twenty(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=121.
        manager.record_qts_update_for_app_device(9, 221, 5, 119, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 221, 5, 121, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 221, 0, 23, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 221, 0, 41, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 221, 0, 58, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 221, 0, 76, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 221, 0, 95, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 221, 0, 122, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 221, 5, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 221, 5, 42, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 221, 5, 59, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 221, 5, 77, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 221, 5, 96, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 221, 5, 123, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 221, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 221, 0, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 221, 0, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 221, 0, 78, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 221, 0, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 221, 0, 124, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 221, 5, 121);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(119));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_twenty(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=122.
        manager.record_qts_update_for_app_device(9, 222, 5, 120, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 222, 5, 122, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 222, 0, 91, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 222, 0, 95, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 222, 0, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 222, 0, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 222, 0, 108, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 222, 0, 111, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 222, 0, 114, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 222, 0, 117, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 222, 0, 123, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 222, 5, 92, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 222, 5, 96, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 222, 5, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 222, 5, 105, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 222, 5, 109, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 222, 5, 112, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 222, 5, 115, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 222, 5, 118, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 222, 5, 124, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 222, 0, 93, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 222, 0, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 222, 0, 102, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 222, 0, 106, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 222, 0, 110, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 222, 0, 113, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 222, 0, 116, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 222, 0, 119, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 222, 0, 125, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 222, 5, 122);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(120));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_twenty(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=123.
        manager.record_qts_update_for_app_device(9, 223, 5, 121, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 223, 5, 123, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=109 {
            manager.record_qts_update_for_app_device(9, 223, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 223, 0, 124, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 223, 5, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 223, 5, 51, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 223, 5, 70, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 223, 5, 89, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 223, 5, 108, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 223, 5, 125, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 223, 0, 94, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 223, 0, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 223, 0, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 223, 0, 107, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 223, 0, 111, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 223, 0, 114, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 223, 0, 117, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 223, 0, 120, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 223, 0, 126, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 223, 5, 123);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(121));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_twenty_one(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=124.
        manager.record_qts_update_for_app_device(9, 224, 5, 122, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 224, 5, 124, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=110 {
            manager.record_qts_update_for_app_device(9, 224, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 224, 0, 125, UkUpdate { kind: None });

        for qts in 1..=111 {
            manager.record_qts_update_for_app_device(0, 224, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 224, 5, 126, UkUpdate { kind: None });

        for qts in 1..=112 {
            manager.record_qts_update_for_app_device(0, 224, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 224, 0, 127, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 224, 5, 124);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(122));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_twenty_one(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=125.
        manager.record_qts_update_for_app_device(9, 225, 5, 123, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 225, 5, 125, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 225, 0, 24, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 225, 0, 42, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 225, 0, 59, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 225, 0, 77, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 225, 0, 96, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 225, 0, 126, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 225, 5, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 225, 5, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 225, 5, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 225, 5, 78, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 225, 5, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 225, 5, 127, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 225, 0, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 225, 0, 44, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 225, 0, 61, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 225, 0, 79, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 225, 0, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 225, 0, 128, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 225, 5, 125);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(123));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_twenty_one(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=126.
        manager.record_qts_update_for_app_device(9, 226, 5, 124, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 226, 5, 126, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 226, 0, 92, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 226, 0, 96, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 226, 0, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 226, 0, 105, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 226, 0, 109, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 226, 0, 112, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 226, 0, 115, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 226, 0, 118, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 226, 0, 126, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 226, 5, 93, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 226, 5, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 226, 5, 102, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 226, 5, 106, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 226, 5, 110, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 226, 5, 113, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 226, 5, 116, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 226, 5, 119, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 226, 5, 127, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 226, 0, 94, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 226, 0, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 226, 0, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 226, 0, 107, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 226, 0, 111, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 226, 0, 114, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 226, 0, 117, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 226, 0, 120, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 226, 0, 128, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 226, 5, 126);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(124));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_twenty_one(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=127.
        manager.record_qts_update_for_app_device(9, 227, 5, 125, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 227, 5, 127, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=113 {
            manager.record_qts_update_for_app_device(9, 227, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 227, 0, 128, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 227, 5, 34, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 227, 5, 53, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 227, 5, 72, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 227, 5, 91, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 227, 5, 110, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 227, 5, 129, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 227, 0, 95, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 227, 0, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 227, 0, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 227, 0, 108, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 227, 0, 112, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 227, 0, 115, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 227, 0, 118, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 227, 0, 121, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 227, 0, 130, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 227, 5, 127);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(125));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_twenty_two(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=128.
        manager.record_qts_update_for_app_device(9, 228, 5, 126, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 228, 5, 128, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=114 {
            manager.record_qts_update_for_app_device(9, 228, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 228, 0, 129, UkUpdate { kind: None });

        for qts in 1..=115 {
            manager.record_qts_update_for_app_device(0, 228, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 228, 5, 130, UkUpdate { kind: None });

        for qts in 1..=116 {
            manager.record_qts_update_for_app_device(0, 228, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 228, 0, 131, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 228, 5, 128);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(126));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_twenty_two(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=129.
        manager.record_qts_update_for_app_device(9, 229, 5, 127, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 229, 5, 129, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 229, 0, 25, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 229, 0, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 229, 0, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 229, 0, 78, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 229, 0, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 229, 0, 130, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 229, 5, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 229, 5, 44, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 229, 5, 61, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 229, 5, 79, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 229, 5, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 229, 5, 131, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 229, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 229, 0, 45, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 229, 0, 62, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 229, 0, 80, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 229, 0, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 229, 0, 132, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 229, 5, 129);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(127));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_twenty_two(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=130.
        manager.record_qts_update_for_app_device(9, 230, 5, 128, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 230, 5, 130, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 230, 0, 93, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 230, 0, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 230, 0, 102, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 230, 0, 106, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 230, 0, 110, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 230, 0, 113, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 230, 0, 116, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 230, 0, 119, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 230, 0, 130, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 230, 5, 94, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 230, 5, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 230, 5, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 230, 5, 107, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 230, 5, 111, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 230, 5, 114, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 230, 5, 117, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 230, 5, 120, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 230, 5, 131, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 230, 0, 95, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 230, 0, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 230, 0, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 230, 0, 108, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 230, 0, 112, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 230, 0, 115, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 230, 0, 118, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 230, 0, 121, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 230, 0, 132, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 230, 5, 130);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(128));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_twenty_two(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=131.
        manager.record_qts_update_for_app_device(9, 231, 5, 129, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 231, 5, 131, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=117 {
            manager.record_qts_update_for_app_device(9, 231, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 231, 0, 132, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 231, 5, 36, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 231, 5, 55, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 231, 5, 74, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 231, 5, 93, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 231, 5, 112, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 231, 5, 133, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 231, 0, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 231, 0, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 231, 0, 106, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 231, 0, 110, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 231, 0, 114, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 231, 0, 117, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 231, 0, 120, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 231, 0, 123, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 231, 0, 134, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 231, 5, 131);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(129));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_twenty_three(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=132.
        manager.record_qts_update_for_app_device(9, 232, 5, 130, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 232, 5, 132, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=118 {
            manager.record_qts_update_for_app_device(9, 232, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 232, 0, 133, UkUpdate { kind: None });

        for qts in 1..=119 {
            manager.record_qts_update_for_app_device(0, 232, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 232, 5, 134, UkUpdate { kind: None });

        for qts in 1..=120 {
            manager.record_qts_update_for_app_device(0, 232, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 232, 0, 135, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 232, 5, 132);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(130));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_twenty_three(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=133.
        manager.record_qts_update_for_app_device(9, 233, 5, 131, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 233, 5, 133, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 233, 0, 26, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 233, 0, 44, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 233, 0, 61, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 233, 0, 79, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 233, 0, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 233, 0, 134, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 233, 5, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 233, 5, 45, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 233, 5, 62, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 233, 5, 80, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 233, 5, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 233, 5, 135, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 233, 0, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 233, 0, 46, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 233, 0, 63, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 233, 0, 81, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 233, 0, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 233, 0, 136, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 233, 5, 133);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(131));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_twenty_three(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=134.
        manager.record_qts_update_for_app_device(9, 234, 5, 132, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 234, 5, 134, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 234, 0, 94, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 234, 0, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 234, 0, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 234, 0, 107, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 234, 0, 111, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 234, 0, 114, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 234, 0, 117, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 234, 0, 120, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 234, 0, 134, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 234, 5, 95, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 234, 5, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 234, 5, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 234, 5, 108, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 234, 5, 112, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 234, 5, 115, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 234, 5, 118, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 234, 5, 121, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 234, 5, 135, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 234, 0, 96, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 234, 0, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 234, 0, 105, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 234, 0, 109, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 234, 0, 113, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 234, 0, 116, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 234, 0, 119, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 234, 0, 122, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 234, 0, 136, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 234, 5, 134);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(132));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_twenty_three(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=135.
        manager.record_qts_update_for_app_device(9, 235, 5, 133, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 235, 5, 135, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=121 {
            manager.record_qts_update_for_app_device(9, 235, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 235, 0, 136, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 235, 5, 38, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 235, 5, 57, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 235, 5, 76, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 235, 5, 95, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 235, 5, 114, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 235, 5, 137, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 235, 0, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 235, 0, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 235, 0, 108, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 235, 0, 112, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 235, 0, 116, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 235, 0, 119, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 235, 0, 122, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 235, 0, 125, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 235, 0, 138, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 235, 5, 135);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(133));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_twenty_four(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=136.
        manager.record_qts_update_for_app_device(9, 236, 5, 134, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 236, 5, 136, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=122 {
            manager.record_qts_update_for_app_device(9, 236, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 236, 0, 137, UkUpdate { kind: None });

        for qts in 1..=123 {
            manager.record_qts_update_for_app_device(0, 236, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 236, 5, 138, UkUpdate { kind: None });

        for qts in 1..=124 {
            manager.record_qts_update_for_app_device(0, 236, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 236, 0, 139, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 236, 5, 136);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(134));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_twenty_four(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=137.
        manager.record_qts_update_for_app_device(9, 237, 5, 135, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 237, 5, 137, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 237, 0, 27, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 237, 0, 45, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 237, 0, 62, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 237, 0, 80, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 237, 0, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 237, 0, 138, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 237, 5, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 237, 5, 46, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 237, 5, 63, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 237, 5, 81, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 237, 5, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 237, 5, 139, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 237, 0, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 237, 0, 47, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 237, 0, 64, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 237, 0, 82, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 237, 0, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 237, 0, 140, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 237, 5, 137);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(135));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_twenty_four(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=138.
        manager.record_qts_update_for_app_device(9, 238, 5, 136, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 238, 5, 138, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 238, 0, 95, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 238, 0, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 238, 0, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 238, 0, 108, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 238, 0, 112, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 238, 0, 115, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 238, 0, 118, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 238, 0, 121, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 238, 0, 138, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 238, 5, 96, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 238, 5, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 238, 5, 105, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 238, 5, 109, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 238, 5, 113, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 238, 5, 116, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 238, 5, 119, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 238, 5, 122, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 238, 5, 139, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 238, 0, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 238, 0, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 238, 0, 106, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 238, 0, 110, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 238, 0, 114, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 238, 0, 117, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 238, 0, 120, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 238, 0, 123, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 238, 0, 140, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 238, 5, 138);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(136));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_twenty_four(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=139.
        manager.record_qts_update_for_app_device(9, 239, 5, 137, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 239, 5, 139, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=125 {
            manager.record_qts_update_for_app_device(9, 239, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 239, 0, 140, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 239, 5, 40, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 239, 5, 59, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 239, 5, 78, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 239, 5, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 239, 5, 116, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 239, 5, 141, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 239, 0, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 239, 0, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 239, 0, 109, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 239, 0, 113, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 239, 0, 117, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 239, 0, 120, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 239, 0, 123, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 239, 0, 126, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 239, 0, 142, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 239, 5, 139);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(137));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_twenty_five(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=140.
        manager.record_qts_update_for_app_device(9, 240, 5, 138, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 240, 5, 140, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=126 {
            manager.record_qts_update_for_app_device(9, 240, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 240, 0, 141, UkUpdate { kind: None });

        for qts in 1..=127 {
            manager.record_qts_update_for_app_device(0, 240, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 240, 5, 142, UkUpdate { kind: None });

        for qts in 1..=128 {
            manager.record_qts_update_for_app_device(0, 240, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 240, 0, 143, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 240, 5, 140);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(138));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_twenty_five(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=141.
        manager.record_qts_update_for_app_device(9, 241, 5, 139, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 241, 5, 141, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 241, 0, 28, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 241, 0, 46, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 241, 0, 63, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 241, 0, 81, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 241, 0, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 241, 0, 142, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 241, 5, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 241, 5, 47, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 241, 5, 64, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 241, 5, 82, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 241, 5, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 241, 5, 143, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 241, 0, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 241, 0, 48, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 241, 0, 65, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 241, 0, 83, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 241, 0, 102, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 241, 0, 144, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 241, 5, 141);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(139));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_twenty_five(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=142.
        manager.record_qts_update_for_app_device(9, 242, 5, 140, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 242, 5, 142, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 242, 0, 96, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 242, 0, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 242, 0, 105, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 242, 0, 109, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 242, 0, 113, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 242, 0, 116, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 242, 0, 119, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 242, 0, 122, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 242, 0, 142, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 242, 5, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 242, 5, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 242, 5, 106, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 242, 5, 110, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 242, 5, 114, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 242, 5, 117, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 242, 5, 120, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 242, 5, 123, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 242, 5, 143, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 242, 0, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 242, 0, 102, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 242, 0, 107, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 242, 0, 111, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 242, 0, 115, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 242, 0, 118, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 242, 0, 121, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 242, 0, 124, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 242, 0, 144, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 242, 5, 142);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(140));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_twenty_five(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=143.
        manager.record_qts_update_for_app_device(9, 243, 5, 141, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 243, 5, 143, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=129 {
            manager.record_qts_update_for_app_device(9, 243, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 243, 0, 144, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 243, 5, 41, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 243, 5, 60, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 243, 5, 79, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 243, 5, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 243, 5, 117, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 243, 5, 145, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 243, 0, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 243, 0, 105, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 243, 0, 110, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 243, 0, 114, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 243, 0, 118, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 243, 0, 121, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 243, 0, 124, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 243, 0, 127, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 243, 0, 146, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 243, 5, 143);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(141));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_twenty_six(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=144.
        manager.record_qts_update_for_app_device(9, 244, 5, 142, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 244, 5, 144, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=130 {
            manager.record_qts_update_for_app_device(9, 244, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 244, 0, 145, UkUpdate { kind: None });

        for qts in 1..=131 {
            manager.record_qts_update_for_app_device(0, 244, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 244, 5, 146, UkUpdate { kind: None });

        for qts in 1..=132 {
            manager.record_qts_update_for_app_device(0, 244, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 244, 0, 147, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 244, 5, 144);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(142));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_twenty_six(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=145.
        manager.record_qts_update_for_app_device(9, 245, 5, 143, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 245, 5, 145, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 245, 0, 29, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 245, 0, 47, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 245, 0, 64, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 245, 0, 82, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 245, 0, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 245, 0, 146, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 245, 5, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 245, 5, 48, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 245, 5, 65, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 245, 5, 83, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 245, 5, 102, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 245, 5, 147, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 245, 0, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 245, 0, 49, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 245, 0, 66, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 245, 0, 84, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 245, 0, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 245, 0, 148, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 245, 5, 145);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(143));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_twenty_six(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=146.
        manager.record_qts_update_for_app_device(9, 246, 5, 144, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 246, 5, 146, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 246, 0, 97, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 246, 0, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 246, 0, 106, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 246, 0, 110, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 246, 0, 114, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 246, 0, 117, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 246, 0, 120, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 246, 0, 123, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 246, 0, 146, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 246, 5, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 246, 5, 102, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 246, 5, 107, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 246, 5, 111, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 246, 5, 115, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 246, 5, 118, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 246, 5, 121, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 246, 5, 124, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 246, 5, 147, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 246, 0, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 246, 0, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 246, 0, 108, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 246, 0, 112, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 246, 0, 116, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 246, 0, 119, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 246, 0, 122, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 246, 0, 125, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 246, 0, 148, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 246, 5, 146);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(144));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_twenty_six(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=147.
        manager.record_qts_update_for_app_device(9, 247, 5, 145, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 247, 5, 147, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=133 {
            manager.record_qts_update_for_app_device(9, 247, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 247, 0, 148, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 247, 5, 42, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 247, 5, 61, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 247, 5, 80, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 247, 5, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 247, 5, 118, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 247, 5, 149, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 247, 0, 102, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 247, 0, 106, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 247, 0, 111, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 247, 0, 115, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 247, 0, 119, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 247, 0, 122, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 247, 0, 125, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 247, 0, 128, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 247, 0, 150, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 247, 5, 147);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(145));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_twenty_seven(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=148.
        manager.record_qts_update_for_app_device(9, 248, 5, 146, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 248, 5, 148, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=134 {
            manager.record_qts_update_for_app_device(9, 248, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 248, 0, 149, UkUpdate { kind: None });

        for qts in 1..=135 {
            manager.record_qts_update_for_app_device(0, 248, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 248, 5, 150, UkUpdate { kind: None });

        for qts in 1..=136 {
            manager.record_qts_update_for_app_device(0, 248, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 248, 0, 151, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 248, 5, 148);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(146));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_twenty_seven(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=149.
        manager.record_qts_update_for_app_device(9, 249, 5, 147, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 249, 5, 149, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 249, 0, 30, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 249, 0, 48, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 249, 0, 65, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 249, 0, 83, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 249, 0, 102, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 249, 0, 150, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 249, 5, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 249, 5, 49, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 249, 5, 66, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 249, 5, 84, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 249, 5, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 249, 5, 151, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 249, 0, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 249, 0, 50, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 249, 0, 67, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 249, 0, 85, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 249, 0, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 249, 0, 152, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 249, 5, 149);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(147));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_twenty_seven(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=150.
        manager.record_qts_update_for_app_device(9, 250, 5, 148, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 250, 5, 150, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 250, 0, 98, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 250, 0, 102, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 250, 0, 107, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 250, 0, 111, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 250, 0, 115, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 250, 0, 118, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 250, 0, 121, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 250, 0, 124, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 250, 0, 150, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 250, 5, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 250, 5, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 250, 5, 108, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 250, 5, 112, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 250, 5, 116, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 250, 5, 119, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 250, 5, 122, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 250, 5, 125, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 250, 5, 151, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 250, 0, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 250, 0, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 250, 0, 109, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 250, 0, 113, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 250, 0, 117, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 250, 0, 120, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 250, 0, 123, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 250, 0, 126, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 250, 0, 152, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 250, 5, 150);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(148));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_twenty_seven(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=151.
        manager.record_qts_update_for_app_device(9, 251, 5, 149, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 251, 5, 151, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=137 {
            manager.record_qts_update_for_app_device(9, 251, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 251, 0, 152, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 251, 5, 43, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 251, 5, 62, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 251, 5, 81, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 251, 5, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 251, 5, 119, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 251, 5, 153, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 251, 0, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 251, 0, 107, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 251, 0, 112, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 251, 0, 116, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 251, 0, 120, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 251, 0, 123, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 251, 0, 126, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 251, 0, 129, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 251, 0, 154, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 251, 5, 151);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(149));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_contiguous_newer_tails_with_extreme_deeper_boundary_round_twenty_eight(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=152.
        manager.record_qts_update_for_app_device(9, 252, 5, 150, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 252, 5, 152, UkUpdate { kind: None });

        // All lower-priority fallback queues have contiguous newer tails but should not be selected.
        for qts in 1..=138 {
            manager.record_qts_update_for_app_device(9, 252, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 252, 0, 153, UkUpdate { kind: None });

        for qts in 1..=139 {
            manager.record_qts_update_for_app_device(0, 252, 5, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 252, 5, 154, UkUpdate { kind: None });

        for qts in 1..=140 {
            manager.record_qts_update_for_app_device(0, 252, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(0, 252, 0, 155, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 252, 5, 152);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(150));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_gap_newer_tails_with_extreme_deeper_boundary_round_twenty_eight(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=153.
        manager.record_qts_update_for_app_device(9, 253, 5, 151, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 253, 5, 153, UkUpdate { kind: None });

        // All lower-priority fallback queues have gap-pattern newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 253, 0, 31, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 253, 0, 49, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 253, 0, 66, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 253, 0, 84, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 253, 0, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 253, 0, 154, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 253, 5, 32, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 253, 5, 50, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 253, 5, 67, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 253, 5, 85, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 253, 5, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 253, 5, 155, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 253, 0, 33, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 253, 0, 51, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 253, 0, 68, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 253, 0, 86, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 253, 0, 105, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 253, 0, 156, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 253, 5, 153);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(151));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_missing_start_newer_tails_with_extreme_deeper_boundary_round_twenty_eight(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=154.
        manager.record_qts_update_for_app_device(9, 254, 5, 152, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 254, 5, 154, UkUpdate { kind: None });

        // All lower-priority fallback queues have missing-start newer tails but should not be selected.
        manager.record_qts_update_for_app_device(9, 254, 0, 99, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 254, 0, 103, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 254, 0, 108, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 254, 0, 112, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 254, 0, 116, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 254, 0, 119, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 254, 0, 122, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 254, 0, 125, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 254, 0, 154, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 254, 5, 100, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 254, 5, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 254, 5, 109, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 254, 5, 113, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 254, 5, 117, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 254, 5, 120, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 254, 5, 123, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 254, 5, 126, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 254, 5, 155, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 254, 0, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 254, 0, 105, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 254, 0, 110, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 254, 0, 114, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 254, 0, 118, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 254, 0, 121, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 254, 0, 124, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 254, 0, 127, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 254, 0, 156, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 254, 5, 154);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(152));
        assert!(!slice.has_gap);
    }

    #[test]
    fn test_qts_updates_prefers_exact_exhausted_after_post_ultra_higher_from_qts_boundary_over_all_lower_priority_mixed_newer_tails_with_extreme_deeper_boundary_round_twenty_eight(
    ) {
        let manager = UpdateStateManager::new();

        // Highest-priority exact queue has stale prefix and no updates after from_qts=155.
        manager.record_qts_update_for_app_device(9, 255, 5, 153, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(9, 255, 5, 155, UkUpdate { kind: None });

        // Lower-priority fallback queues carry mixed newer tails but should not be selected.
        for qts in 1..=141 {
            manager.record_qts_update_for_app_device(9, 255, 0, qts, UkUpdate { kind: None });
        }
        manager.record_qts_update_for_app_device(9, 255, 0, 156, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 255, 5, 44, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 255, 5, 63, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 255, 5, 82, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 255, 5, 101, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 255, 5, 120, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 255, 5, 157, UkUpdate { kind: None });

        manager.record_qts_update_for_app_device(0, 255, 0, 104, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 255, 0, 108, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 255, 0, 113, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 255, 0, 117, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 255, 0, 121, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 255, 0, 124, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 255, 0, 127, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 255, 0, 130, UkUpdate { kind: None });
        manager.record_qts_update_for_app_device(0, 255, 0, 158, UkUpdate { kind: None });

        let slice = manager.qts_updates_since_for_app_device(9, 255, 5, 155);
        assert_eq!(slice.updates.len(), 0);
        assert_eq!(slice.earliest_pts, Some(153));
        assert!(!slice.has_gap);
    }
}
