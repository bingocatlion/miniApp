//! Dialog业务存储库接口
//!
//! 提供对话（Dialogs）的完整CRUD操作，支持：
//! - 按peer_id获取对话
//! - 批量更新固定顺序
//! - 按folder_id查询
//! - 管理对话元数据（unread_count, pts, folder_id, etc.)

use im_protocol::{
    protocol::{
        MessagesGetDialogsRequest, MessagesGetDialogsResponse, MessagesGetPeerDialogsResponse,
        StateEntry,
    },
    ProtocolResult,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;
use std::time::Duration;

use super::AuthSessionScope;

/// The current reader position and any PTS records committed by one canonical read.
pub struct EnvelopeDmRead {
    pub pts: i64,
    pub updates: Vec<crate::updates::types::UpdateMessage>,
}

const DEFAULT_DIALOG_REPOSITORY_SLOW_QUERY_MS: u64 = 100;

/// Return the configured dialog repository slow-query threshold.
///
/// `DIALOG_REPOSITORY_SLOW_QUERY_MS=0` disables logging. Invalid values fall
/// back to the default so a bad deployment override does not silently remove
/// observability.
pub(crate) fn dialog_repository_slow_query_threshold() -> Option<Duration> {
    dialog_repository_slow_query_threshold_from_env_value(
        std::env::var("DIALOG_REPOSITORY_SLOW_QUERY_MS")
            .ok()
            .as_deref(),
    )
}

pub(crate) fn dialog_repository_slow_query_threshold_from_env_value(
    value: Option<&str>,
) -> Option<Duration> {
    let threshold_ms = value
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_DIALOG_REPOSITORY_SLOW_QUERY_MS);

    if threshold_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(threshold_ms))
    }
}

pub(crate) fn dialog_repository_operation_is_slow(
    elapsed: Duration,
    threshold: Option<Duration>,
) -> bool {
    threshold.is_some_and(|threshold| elapsed >= threshold)
}

pub(crate) fn log_dialog_repository_slow_operation(
    backend: &'static str,
    op_name: &'static str,
    elapsed: Duration,
    threshold: Option<Duration>,
) {
    if !dialog_repository_operation_is_slow(elapsed, threshold) {
        return;
    }

    let repository = "dialog";
    let elapsed_ms = elapsed.as_millis() as u64;
    let threshold_ms = threshold.unwrap_or_default().as_millis() as u64;
    tracing::warn!(
        target: "repository_slow_query",
        backend,
        repository,
        op_name,
        elapsed_ms,
        threshold_ms,
        "repository slow query"
    );
}

/// 对话数据模型
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogData {
    pub app_id: i64,
    /// 会话所属用户。私聊会话必须持久化该字段，群聊 / 频道可为空。
    #[serde(default)]
    pub owner_user_id: Option<i64>,
    pub peer_type: String, // "user" / "chat" / "channel"
    pub peer_id: i64,
    pub top_message: i64,
    pub read_inbox_max: i64,
    pub unread_count: i32,
    pub pts: i64,
    pub folder_id: i32,
    pub pinned_order: Option<i32>,
    pub notify_settings: Option<Value>,
    pub notify_settings_from: Option<i64>,
    pub updated_at: i64,
}

/// 商业化会话列表的统一排序规则。
///
/// 规则与 `messages.getDialogs` 保持一致：置顶优先、置顶顺序升序、最后活动时间
/// 倒序、`top_message` 倒序，最后用 peer 类型和 peer ID 稳定打散同序键。
pub fn compare_dialog_list_order(left: &DialogData, right: &DialogData) -> Ordering {
    let left_pinned_rank = if left.pinned_order.is_some() { 0 } else { 1 };
    let right_pinned_rank = if right.pinned_order.is_some() { 0 } else { 1 };

    left_pinned_rank
        .cmp(&right_pinned_rank)
        .then_with(|| {
            left.pinned_order
                .unwrap_or(i32::MAX)
                .cmp(&right.pinned_order.unwrap_or(i32::MAX))
        })
        .then_with(|| right.updated_at.cmp(&left.updated_at))
        .then_with(|| right.top_message.cmp(&left.top_message))
        .then_with(|| left.peer_type.cmp(&right.peer_type))
        .then_with(|| left.peer_id.cmp(&right.peer_id))
}

pub fn sort_dialog_list(dialogs: &mut [DialogData]) {
    dialogs.sort_by(compare_dialog_list_order);
}

pub fn paginate_dialog_list(
    mut dialogs: Vec<DialogData>,
    offset: i32,
    limit: i32,
) -> Vec<DialogData> {
    sort_dialog_list(&mut dialogs);
    let start = offset.max(0) as usize;
    let take = if limit <= 0 {
        dialogs.len().saturating_sub(start)
    } else {
        limit as usize
    };
    dialogs.into_iter().skip(start).take(take).collect()
}

/// Dialog Repository Trait - 对话数据CRUD操作
pub trait DialogRepository: Send + Sync {
    /// Reads a canonical dialog page and its account positions when this backend supports Wire2.
    fn read_envelope_dialog_page(
        &self,
        _scope: &AuthSessionScope,
        _request: &MessagesGetDialogsRequest,
    ) -> ProtocolResult<Option<MessagesGetDialogsResponse>> {
        Ok(None)
    }

    /// Reads the owner's canonical dialogs selected by user peers or one opaque push reference.
    fn read_envelope_peer_dialogs(
        &self,
        _scope: &AuthSessionScope,
        _peer_ids: &[i64],
        _push_ref: Option<uuid::Uuid>,
    ) -> ProtocolResult<Option<MessagesGetPeerDialogsResponse>> {
        Ok(None)
    }

    /// Advances a canonical private read position and commits both participants' receipts.
    fn mark_envelope_dm_read(
        &self,
        _scope: &AuthSessionScope,
        _peer_id: i64,
        _max_conv_seq: i64,
    ) -> ProtocolResult<Option<EnvelopeDmRead>> {
        Ok(None)
    }

    /// Atomically persists a canonical DM pin and its account SEQ entry if the owner has that dialog.
    fn set_envelope_dm_pinned(
        &self,
        _scope: &AuthSessionScope,
        _peer_id: i64,
        _pinned: bool,
    ) -> ProtocolResult<Option<StateEntry>> {
        Ok(None)
    }

    /// Reorders canonical DM pins and returns the committed SEQ entries when they own the request.
    fn reorder_envelope_dm_pins(
        &self,
        _scope: &AuthSessionScope,
        _folder_id: i32,
        _peer_ids: &[i64],
        _contains_other_peers: bool,
        _force: bool,
    ) -> ProtocolResult<Option<Vec<StateEntry>>> {
        Ok(None)
    }

    /// 创建或更新对话
    fn upsert_dialog(&self, dialog: &DialogData) -> ProtocolResult<()>;

    /// 获取单个对话
    fn get_dialog(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
    ) -> ProtocolResult<Option<DialogData>>;

    /// 按会话所属用户获取单个对话。
    ///
    /// 私聊会话必须使用 owner_user_id 作为持久化身份的一部分，避免同一个
    /// app 下多个用户指向同一个 peer_user 时互相覆盖。群聊 / 频道可继续
    /// 通过 owner_user_id = None 查询。
    fn get_dialog_for_owner(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
    ) -> ProtocolResult<Option<DialogData>>;

    /// 获取所有固定对话（按pinned_order排序）
    fn get_pinned_dialogs(&self, app_id: i64, limit: i32) -> ProtocolResult<Vec<DialogData>>;

    /// 获取指定 owner 可见的固定对话。
    ///
    /// 私聊按 owner_user_id 精确隔离，并兼容 owner_user_id=None 的旧私聊行；
    /// 群聊 / 频道仍沿用 owner_user_id=None 的共享会话语义。
    fn get_pinned_dialogs_for_owner(
        &self,
        app_id: i64,
        owner_user_id: i64,
        limit: i32,
    ) -> ProtocolResult<Vec<DialogData>> {
        if limit <= 0 {
            return Ok(Vec::new());
        }

        let mut dialogs = self
            .get_pinned_dialogs(app_id, i32::MAX)?
            .into_iter()
            .filter(|dialog| {
                dialog.peer_type != "user"
                    || dialog.owner_user_id == Some(owner_user_id)
                    || dialog.owner_user_id.is_none()
            })
            .collect::<Vec<_>>();
        dialogs.truncate(limit as usize);
        Ok(dialogs)
    }

    /// 按folder_id获取对话列表
    fn list_dialogs_by_folder(
        &self,
        app_id: i64,
        folder_id: i32,
        limit: i32,
    ) -> ProtocolResult<Vec<DialogData>>;

    /// 获取指定 owner 可见的 folder 对话。
    ///
    /// 私聊按 owner_user_id 精确隔离，并兼容 owner_user_id=None 的旧私聊行；
    /// 群聊 / 频道仍沿用 owner_user_id=None 的共享会话语义。必须先按 owner
    /// 过滤再应用 limit，避免其他 owner 的 folder 会话占用分页窗口。
    fn list_dialogs_by_folder_for_owner(
        &self,
        app_id: i64,
        owner_user_id: i64,
        folder_id: i32,
        limit: i32,
    ) -> ProtocolResult<Vec<DialogData>> {
        if limit <= 0 {
            return Ok(Vec::new());
        }

        let mut dialogs = self
            .list_dialogs_by_folder(app_id, folder_id, i32::MAX)?
            .into_iter()
            .filter(|dialog| {
                dialog.peer_type != "user"
                    || dialog.owner_user_id == Some(owner_user_id)
                    || dialog.owner_user_id.is_none()
            })
            .collect::<Vec<_>>();
        dialogs.truncate(limit as usize);
        Ok(dialogs)
    }

    /// 列出所有用户对话（分页）
    fn list_all_dialogs(
        &self,
        app_id: i64,
        offset: i32,
        limit: i32,
    ) -> ProtocolResult<Vec<DialogData>>;

    /// 列出指定 owner 的对话（分页）。
    ///
    /// 对私聊会话按 owner_user_id 精确隔离；群聊 / 频道仍允许 owner_user_id
    /// 为空，便于保留现有共享会话语义。
    fn list_all_dialogs_for_owner(
        &self,
        app_id: i64,
        owner_user_id: i64,
        offset: i32,
        limit: i32,
    ) -> ProtocolResult<Vec<DialogData>>;

    /// 更新对话的fixed_order字段
    fn update_pinned_order(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
        pinned_order: Option<i32>,
    ) -> ProtocolResult<()>;

    /// 批量更新fixed_order（用于reorderPinnedDialogs）
    fn bulk_update_pinned_orders(
        &self,
        app_id: i64,
        updates: Vec<(String, i64, i32)>,
    ) -> ProtocolResult<()>;

    /// 按 owner 更新置顶顺序。
    ///
    /// 私聊必须传入 caller owner；如果存在 owner_user_id=None 的旧行则迁移式更新
    /// 该旧行，不会匹配其他非空 owner。
    fn update_pinned_order_for_owner(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
        pinned_order: Option<i32>,
    ) -> ProtocolResult<()> {
        if peer_type == "user" {
            if let Some(mut dialog) =
                self.get_dialog_for_owner_or_legacy(app_id, owner_user_id, peer_type, peer_id)?
            {
                dialog.pinned_order = pinned_order;
                self.upsert_dialog(&dialog)?;
            }
            return Ok(());
        }
        self.update_pinned_order(app_id, peer_type, peer_id, pinned_order)
    }

    /// 批量按 owner 更新置顶顺序。
    fn bulk_update_pinned_orders_for_owner(
        &self,
        app_id: i64,
        owner_user_id: i64,
        updates: Vec<(String, i64, i32)>,
    ) -> ProtocolResult<()> {
        for (peer_type, peer_id, pinned_order) in updates {
            let owner = if peer_type == "user" {
                Some(owner_user_id)
            } else {
                None
            };
            self.update_pinned_order_for_owner(
                app_id,
                owner,
                &peer_type,
                peer_id,
                Some(pinned_order),
            )?;
        }
        Ok(())
    }

    /// 更新对话其他字段
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    fn update_dialog_fields(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
        unread_count: Option<i32>,
        read_inbox_max: Option<i64>,
        pts: Option<i64>,
        folder_id: Option<i32>,
    ) -> ProtocolResult<()>;

    /// 按 owner 精确读取对话，兼容 owner 字段落库前的 `owner_user_id=None` 旧行。
    ///
    /// 新私聊写入必须使用具体 owner；这里的 fallback 仅用于读写历史数据，
    /// 且不会匹配其他非空 owner，避免跨用户污染。
    fn get_dialog_for_owner_or_legacy(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
    ) -> ProtocolResult<Option<DialogData>> {
        if let Some(dialog) =
            self.get_dialog_for_owner(app_id, owner_user_id, peer_type, peer_id)?
        {
            return Ok(Some(dialog));
        }
        if owner_user_id.is_some() {
            return self.get_dialog_for_owner(app_id, None, peer_type, peer_id);
        }
        Ok(None)
    }

    /// 按 owner 更新对话字段。
    ///
    /// 私聊必须传入 `Some(owner_user_id)`，避免 readHistory、未读数或 folder
    /// 更新误写同一 peer 下其他用户的私聊会话。群聊 / 频道使用 `None`。
    // Established signature; bundling these parameters into a struct would change its API.
    #[allow(clippy::too_many_arguments)]
    fn update_dialog_fields_for_owner(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
        unread_count: Option<i32>,
        read_inbox_max: Option<i64>,
        pts: Option<i64>,
        folder_id: Option<i32>,
    ) -> ProtocolResult<()> {
        if let Some(mut dialog) =
            self.get_dialog_for_owner_or_legacy(app_id, owner_user_id, peer_type, peer_id)?
        {
            if let Some(v) = unread_count {
                dialog.unread_count = v;
            }
            if let Some(v) = read_inbox_max {
                dialog.read_inbox_max = v;
            }
            if let Some(v) = pts {
                dialog.pts = v;
            }
            if let Some(v) = folder_id {
                dialog.folder_id = v;
            }
            self.upsert_dialog(&dialog)?;
        }
        Ok(())
    }

    /// 删除对话（软删除）
    fn delete_dialog(&self, app_id: i64, peer_type: &str, peer_id: i64) -> ProtocolResult<()>;

    /// 按 owner 删除对话。
    ///
    /// 私聊必须传入 caller owner，只删除该 owner 的私聊会话，并兼容
    /// `owner_user_id=None` 的旧私聊行；群聊 / 频道继续使用共享会话语义。
    fn delete_dialog_for_owner(
        &self,
        app_id: i64,
        _owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
    ) -> ProtocolResult<()> {
        if peer_type == "user" {
            return Ok(());
        }
        self.delete_dialog(app_id, peer_type, peer_id)
    }

    /// 获取下一个pinned_order值
    fn get_next_pinned_order(&self, app_id: i64) -> ProtocolResult<i32>;

    /// 获取对话总数
    fn count_dialogs(&self, app_id: i64) -> ProtocolResult<i64>;

    /// 获取指定 owner 可见的对话总数。
    ///
    /// 私聊按 owner_user_id 隔离；群聊 / 频道使用 owner_user_id=None 的共享语义。
    fn count_dialogs_for_owner(&self, app_id: i64, owner_user_id: i64) -> ProtocolResult<i64> {
        Ok(self
            .list_all_dialogs_for_owner(app_id, owner_user_id, 0, i32::MAX)?
            .len() as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Write};
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::fmt::MakeWriter;

    #[derive(Clone, Default)]
    struct CapturedLogs {
        bytes: Arc<Mutex<Vec<u8>>>,
    }

    impl CapturedLogs {
        fn text(&self) -> String {
            let bytes = self.bytes.lock().expect("captured logs mutex poisoned");
            String::from_utf8(bytes.clone()).expect("captured logs should be utf-8")
        }
    }

    struct CapturedLogWriter {
        bytes: Arc<Mutex<Vec<u8>>>,
    }

    impl Write for CapturedLogWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.bytes
                .lock()
                .expect("captured logs mutex poisoned")
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for CapturedLogs {
        type Writer = CapturedLogWriter;

        fn make_writer(&'a self) -> Self::Writer {
            CapturedLogWriter {
                bytes: Arc::clone(&self.bytes),
            }
        }
    }

    #[test]
    fn dialog_repository_slow_query_threshold_defaults_and_can_be_disabled() {
        assert_eq!(
            dialog_repository_slow_query_threshold_from_env_value(None),
            Some(Duration::from_millis(
                DEFAULT_DIALOG_REPOSITORY_SLOW_QUERY_MS
            ))
        );
        assert_eq!(
            dialog_repository_slow_query_threshold_from_env_value(Some("250")),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            dialog_repository_slow_query_threshold_from_env_value(Some("0")),
            None
        );
        assert_eq!(
            dialog_repository_slow_query_threshold_from_env_value(Some("invalid")),
            Some(Duration::from_millis(
                DEFAULT_DIALOG_REPOSITORY_SLOW_QUERY_MS
            ))
        );
    }

    #[test]
    fn dialog_repository_slow_query_detection_uses_threshold_inclusively() {
        let threshold = Some(Duration::from_millis(100));
        assert!(!dialog_repository_operation_is_slow(
            Duration::from_millis(99),
            threshold
        ));
        assert!(dialog_repository_operation_is_slow(
            Duration::from_millis(100),
            threshold
        ));
        assert!(!dialog_repository_operation_is_slow(
            Duration::from_millis(10_000),
            None
        ));
    }

    #[test]
    fn dialog_repository_slow_query_log_is_filterable_and_sanitized_json() {
        let captured = CapturedLogs::default();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .with_writer(captured.clone())
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            log_dialog_repository_slow_operation(
                "diesel",
                "dialog_repository.diesel.list_all_dialogs_for_owner",
                Duration::from_millis(7),
                Some(Duration::from_millis(1)),
            );
        });

        let output = captured.text();
        assert!(
            output.contains("\"target\":\"repository_slow_query\""),
            "dialog repository slow-query logs must use the shared route target: {output}"
        );
        assert!(output.contains("\"message\":\"repository slow query\""));
        assert!(output.contains("\"backend\":\"diesel\""));
        assert!(output.contains("\"repository\":\"dialog\""));
        assert!(
            output.contains("\"op_name\":\"dialog_repository.diesel.list_all_dialogs_for_owner\"")
        );
        assert!(output.contains("\"elapsed_ms\":7"));
        assert!(output.contains("\"threshold_ms\":1"));
        assert!(
            !output.contains("select ")
                && !output.contains("insert ")
                && !output.contains("update ")
                && !output.contains("delete ")
                && !output.contains("notify_settings")
                && !output.contains("peer_id"),
            "dialog repository slow-query logs must not include SQL or dialog identifiers: {output}"
        );
    }

    #[test]
    fn dialog_repository_slow_query_logs_disable_when_threshold_is_zero() {
        let captured = CapturedLogs::default();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .with_writer(captured.clone())
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            log_dialog_repository_slow_operation(
                "diesel",
                "dialog_repository.diesel.list_all_dialogs_for_owner",
                Duration::from_millis(100),
                None,
            );
        });

        assert!(
            captured.text().trim().is_empty(),
            "disabled dialog repository slow-query thresholds must not emit logs"
        );
    }
}
