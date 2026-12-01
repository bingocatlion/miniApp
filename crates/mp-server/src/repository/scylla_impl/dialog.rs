/*
 * @Description: The world is beautiful because of you, keep moving forward, young man
 * @Author: Lion
 * @version: 1.0.0
 * @Date: 2026-04-17 20:19:26
 * @LastEditors: Lion
 * @LastEditTime: 2026-04-17 20:19:26
 */
//! ScyllaDB Dialog Repository 原生实现

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use scylla::statement::batch::{Batch, BatchType};

use crate::repository::dialog_repository::{
    dialog_repository_slow_query_threshold, log_dialog_repository_slow_operation,
    paginate_dialog_list, sort_dialog_list, DialogData, DialogRepository, FolderEdit,
};
use crate::repository::RepositoryError;
use im_protocol::{ProtocolError, ProtocolResult};
use mp_im::routing::dialog_state::folders::{final_folder_edits, ordered_folder_snapshots};

fn dialog_updated_at(timestamp: i64) -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp(timestamp, 0).unwrap_or_else(Utc::now)
}

type DialogRow = (
    i64,
    Option<i64>,
    String,
    i64,
    i64,
    i64,
    i32,
    i64,
    i32,
    Option<i32>,
    Option<String>,
    Option<i64>,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
);

const SELECT_COLUMNS: &str = "app_id, owner_user_id, peer_type, peer_id, top_message, read_inbox_max, \
    unread_count, pts, folder_id, pinned_order, notify_settings, notify_settings_from, updated_at, deleted_at";

const SHARED_DIALOG_OWNER_SENTINEL: i64 = i64::MIN;

fn owner_to_storage_key(owner_user_id: Option<i64>) -> i64 {
    owner_user_id.unwrap_or(SHARED_DIALOG_OWNER_SENTINEL)
}

fn owner_from_storage_key(owner_user_id: Option<i64>) -> Option<i64> {
    match owner_user_id {
        Some(SHARED_DIALOG_OWNER_SENTINEL) | None => None,
        other => other,
    }
}

#[derive(Clone)]
pub struct ScyllaDialogRepository {
    session: Arc<Session>,
}

impl ScyllaDialogRepository {
    pub fn new(session: Arc<Session>) -> Self {
        Self { session }
    }

    fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl FnOnce() -> Result<T, RepositoryError>,
    ) -> Result<T, RepositoryError> {
        let started_at = std::time::Instant::now();
        let result = op();
        log_dialog_repository_slow_operation(
            "scylladb",
            op_name,
            started_at.elapsed(),
            dialog_repository_slow_query_threshold(),
        );
        result
    }

    async fn init_schema(&self) -> Result<(), RepositoryError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS dialogs (\
                    app_id bigint,\
                    owner_user_id bigint,\
                    peer_type text,\
                    peer_id bigint,\
                    top_message bigint,\
                    read_inbox_max bigint,\
                    unread_count int,\
                    pts bigint,\
                    folder_id int,\
                    pinned_order int,\
                    notify_settings text,\
                    notify_settings_from bigint,\
                    created_at timestamp,\
                    updated_at timestamp,\
                    deleted_at timestamp,\
                    PRIMARY KEY ((app_id, owner_user_id), peer_type, peer_id)\
                )",
                &[],
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;
        Ok(())
    }

    fn row_to_dialog(row: DialogRow) -> Result<Option<DialogData>, RepositoryError> {
        let (
            app_id,
            owner_user_id,
            peer_type,
            peer_id,
            top_message,
            read_inbox_max,
            unread_count,
            pts,
            folder_id,
            pinned_order,
            notify_settings,
            notify_settings_from,
            updated_at,
            deleted_at,
        ) = row;

        if deleted_at.is_some() {
            return Ok(None);
        }

        let notify_settings = notify_settings
            .map(|raw| serde_json::from_str::<serde_json::Value>(&raw))
            .transpose()
            .map_err(|e| RepositoryError::Serialization(e.to_string()))?;

        Ok(Some(DialogData {
            app_id,
            owner_user_id: owner_from_storage_key(owner_user_id),
            peer_type,
            peer_id,
            top_message,
            read_inbox_max,
            unread_count,
            pts,
            folder_id,
            pinned_order,
            notify_settings,
            notify_settings_from,
            updated_at: updated_at.unwrap_or_else(Utc::now).timestamp(),
        }))
    }

    async fn upsert_dialog_async(&self, dialog: &DialogData) -> Result<(), RepositoryError> {
        self.init_schema().await?;

        let query = "INSERT INTO dialogs (\
            app_id, owner_user_id, peer_type, peer_id, top_message, read_inbox_max, unread_count, pts, folder_id,\
            pinned_order, notify_settings, notify_settings_from, created_at, updated_at, deleted_at\
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)";

        let now = Utc::now();
        let updated_at = dialog_updated_at(dialog.updated_at);
        let notify_settings = dialog
            .notify_settings
            .as_ref()
            .map(|v| serde_json::to_string(v).unwrap_or_default());

        self.session
            .query_unpaged(
                query,
                (
                    dialog.app_id,
                    owner_to_storage_key(dialog.owner_user_id),
                    &dialog.peer_type,
                    dialog.peer_id,
                    dialog.top_message,
                    dialog.read_inbox_max,
                    dialog.unread_count,
                    dialog.pts,
                    dialog.folder_id,
                    dialog.pinned_order,
                    notify_settings,
                    dialog.notify_settings_from,
                    now,
                    updated_at,
                    Option::<DateTime<Utc>>::None,
                ),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        Ok(())
    }

    async fn get_dialog_async(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
    ) -> Result<Option<DialogData>, RepositoryError> {
        self.init_schema().await?;

        let query = format!(
            "SELECT {} FROM dialogs WHERE app_id = ? AND peer_type = ? AND peer_id = ? ALLOW FILTERING",
            SELECT_COLUMNS
        );

        let result = self
            .session
            .query_unpaged(query.as_str(), (app_id, peer_type, peer_id))
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        if let Some(row) = rows
            .maybe_first_row::<DialogRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            return Self::row_to_dialog(row);
        }
        Ok(None)
    }

    async fn get_dialog_for_owner_async(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
    ) -> Result<Option<DialogData>, RepositoryError> {
        self.init_schema().await?;

        let query = format!(
            "SELECT {} FROM dialogs WHERE app_id = ? AND owner_user_id = ? AND peer_type = ? AND peer_id = ?",
            SELECT_COLUMNS
        );
        let owner_storage_key = owner_to_storage_key(owner_user_id);

        let result = self
            .session
            .query_unpaged(
                query.as_str(),
                (app_id, owner_storage_key, peer_type, peer_id),
            )
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        if let Some(row) = rows
            .maybe_first_row::<DialogRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            return Self::row_to_dialog(row);
        }
        Ok(None)
    }

    async fn load_all_dialogs_by_app(
        &self,
        app_id: i64,
    ) -> Result<Vec<DialogData>, RepositoryError> {
        self.init_schema().await?;

        let query = format!(
            "SELECT {} FROM dialogs WHERE app_id = ? ALLOW FILTERING",
            SELECT_COLUMNS
        );
        let result = self
            .session
            .query_unpaged(query.as_str(), (app_id,))
            .await
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let rows = result
            .into_rows_result()
            .map_err(|e| RepositoryError::Query(e.to_string()))?;

        let mut dialogs = Vec::new();
        for row in rows
            .rows::<DialogRow>()
            .map_err(|e| RepositoryError::Query(e.to_string()))?
        {
            let row = row.map_err(|e| RepositoryError::Query(e.to_string()))?;
            if let Some(dialog) = Self::row_to_dialog(row)? {
                dialogs.push(dialog);
            }
        }

        Ok(dialogs)
    }
}

fn block_on_dialog<F, T>(future: F) -> Result<T, RepositoryError>
where
    F: Future<Output = Result<T, RepositoryError>> + Send,
    T: Send,
{
    let run = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| RepositoryError::Internal(format!("runtime build failed: {}", e)))?;
        runtime.block_on(future)
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let joined = std::thread::scope(|scope| scope.spawn(run).join());
        match joined {
            Ok(result) => result,
            Err(_) => Err(RepositoryError::Internal(
                "dialog runtime bridge thread panicked".to_string(),
            )),
        }
    } else {
        run()
    }
}

fn map_repo_error(err: RepositoryError) -> ProtocolError {
    match err {
        RepositoryError::Validation(message) => ProtocolError::RpcError { code: 400, message },
        RepositoryError::NotFound(message) => ProtocolError::RpcError { code: 404, message },
        RepositoryError::AlreadyExists(message) => ProtocolError::RpcError { code: 409, message },
        other => ProtocolError::InternalError(other.to_string()),
    }
}

impl DialogRepository for ScyllaDialogRepository {
    fn upsert_dialog(&self, dialog: &DialogData) -> ProtocolResult<()> {
        self.observe_slow_query("dialog_repository.scylladb.upsert_dialog", || {
            block_on_dialog(self.clone().upsert_dialog_async(dialog))
        })
        .map_err(map_repo_error)
    }

    fn get_dialog(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
    ) -> ProtocolResult<Option<DialogData>> {
        self.observe_slow_query("dialog_repository.scylladb.get_dialog", || {
            block_on_dialog(self.clone().get_dialog_async(app_id, peer_type, peer_id))
        })
        .map_err(map_repo_error)
    }

    fn get_dialog_for_owner(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
    ) -> ProtocolResult<Option<DialogData>> {
        self.observe_slow_query("dialog_repository.scylladb.get_dialog_for_owner", || {
            block_on_dialog(self.clone().get_dialog_for_owner_async(
                app_id,
                owner_user_id,
                peer_type,
                peer_id,
            ))
        })
        .map_err(map_repo_error)
    }

    fn get_pinned_dialogs(&self, app_id: i64, limit: i32) -> ProtocolResult<Vec<DialogData>> {
        self.observe_slow_query("dialog_repository.scylladb.get_pinned_dialogs", || {
            block_on_dialog(async move {
                let mut dialogs = self.clone().load_all_dialogs_by_app(app_id).await?;
                dialogs.retain(|d| d.pinned_order.is_some());
                dialogs.sort_by_key(|d| d.pinned_order.unwrap_or(i32::MAX));
                dialogs.truncate(limit.max(0) as usize);
                Ok(dialogs)
            })
        })
        .map_err(map_repo_error)
    }

    fn list_dialogs_by_folder(
        &self,
        app_id: i64,
        folder_id: i32,
        limit: i32,
    ) -> ProtocolResult<Vec<DialogData>> {
        self.observe_slow_query("dialog_repository.scylladb.list_dialogs_by_folder", || {
            block_on_dialog(async move {
                let mut dialogs = self.clone().load_all_dialogs_by_app(app_id).await?;
                dialogs.retain(|d| d.folder_id == folder_id);
                sort_dialog_list(&mut dialogs);
                if limit > 0 && dialogs.len() > limit as usize {
                    dialogs.truncate(limit as usize);
                }
                Ok(dialogs)
            })
        })
        .map_err(map_repo_error)
    }

    fn list_all_dialogs(
        &self,
        app_id: i64,
        offset: i32,
        limit: i32,
    ) -> ProtocolResult<Vec<DialogData>> {
        self.observe_slow_query("dialog_repository.scylladb.list_all_dialogs", || {
            block_on_dialog(async move {
                let mut dialogs = self.clone().load_all_dialogs_by_app(app_id).await?;
                Ok(paginate_dialog_list(
                    std::mem::take(&mut dialogs),
                    offset,
                    limit,
                ))
            })
        })
        .map_err(map_repo_error)
    }

    fn list_all_dialogs_for_owner(
        &self,
        app_id: i64,
        owner_user_id: i64,
        offset: i32,
        limit: i32,
    ) -> ProtocolResult<Vec<DialogData>> {
        self.observe_slow_query(
            "dialog_repository.scylladb.list_all_dialogs_for_owner",
            || {
                block_on_dialog(async move {
                    let mut dialogs = self.clone().load_all_dialogs_by_app(app_id).await?;
                    dialogs.retain(|d| {
                        d.owner_user_id == Some(owner_user_id)
                            || (d.owner_user_id.is_none()
                                && !d.peer_type.eq_ignore_ascii_case("user"))
                    });
                    Ok(paginate_dialog_list(dialogs, offset, limit))
                })
            },
        )
        .map_err(map_repo_error)
    }

    fn update_pinned_order(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
        pinned_order: Option<i32>,
    ) -> ProtocolResult<()> {
        self.observe_slow_query("dialog_repository.scylladb.update_pinned_order", || {
            block_on_dialog(async move {
                if let Some(mut dialog) = self.get_dialog_async(app_id, peer_type, peer_id).await? {
                    dialog.pinned_order = pinned_order;
                    self.upsert_dialog_async(&dialog).await?;
                }
                Ok(())
            })
        })
        .map_err(map_repo_error)
    }

    fn bulk_update_pinned_orders(
        &self,
        app_id: i64,
        updates: Vec<(String, i64, i32)>,
    ) -> ProtocolResult<()> {
        self.observe_slow_query(
            "dialog_repository.scylladb.bulk_update_pinned_orders",
            || {
                block_on_dialog(async move {
                    for (peer_type, peer_id, pinned_order) in updates {
                        if let Some(mut dialog) =
                            self.get_dialog_async(app_id, &peer_type, peer_id).await?
                        {
                            dialog.pinned_order = Some(pinned_order);
                            self.upsert_dialog_async(&dialog).await?;
                        }
                    }
                    Ok(())
                })
            },
        )
        .map_err(map_repo_error)
    }

    /// Changes only the rank on the scoped dialog, leaving the other owners' rows and snapshot fields intact.
    fn update_pinned_order_for_owner(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
        pinned_order: Option<i32>,
    ) -> ProtocolResult<()> {
        self.observe_slow_query("dialog_repository.scylladb.update_pinned_order_for_owner", || {
            block_on_dialog(async {
                let mut dialog = self.get_dialog_for_owner_async(app_id, owner_user_id, peer_type, peer_id).await?;
                if dialog.is_none() && peer_type == "user" && owner_user_id.is_some() {
                    dialog = self.get_dialog_for_owner_async(app_id, None, peer_type, peer_id).await?;
                }
                if let Some(dialog) = dialog {
                    self.session
                        .query_unpaged(
                            "UPDATE dialogs SET pinned_order = ?, updated_at = ?
                             WHERE app_id = ? AND owner_user_id = ? AND peer_type = ? AND peer_id = ? IF EXISTS",
                            (pinned_order, Utc::now(), app_id, owner_to_storage_key(dialog.owner_user_id), peer_type, peer_id),
                        )
                        .await
                        .map_err(|error| RepositoryError::Query(error.to_string()))?;
                }
                Ok(())
            })
        }).map_err(map_repo_error)
    }

    /// Applies the validated assignments in one logged batch, using full snapshot keys.
    fn move_dialogs_to_folders_for_owner(
        &self,
        app_id: i64,
        caller_id: i64,
        edits: &[FolderEdit],
    ) -> ProtocolResult<Vec<DialogData>> {
        self.observe_slow_query(
            "dialog_repository.scylladb.move_dialogs_to_folders_for_owner",
            || {
                block_on_dialog(async {
                    let mut values = Vec::new();
                    let mut snapshots = HashMap::new();
                    for edit in final_folder_edits(edits) {
                        let (peer_type, peer_id) = edit.key.storage_peer();
                        let owner = edit.key.owner(caller_id);
                        let mut snapshot = self
                            .get_dialog_for_owner_async(app_id, owner, peer_type, peer_id)
                            .await?;
                        if snapshot.is_none() && owner.is_some() {
                            snapshot = self
                                .get_dialog_for_owner_async(app_id, None, peer_type, peer_id)
                                .await?;
                        }
                        if let Some(mut snapshot) = snapshot {
                            let owner_key = owner_to_storage_key(snapshot.owner_user_id);
                            values.push((edit.folder_id, app_id, owner_key, peer_type, peer_id));
                            if snapshot.owner_user_id == owner {
                                snapshot.folder_id = edit.folder_id;
                                snapshots.insert(edit.key, snapshot);
                            }
                        }
                    }
                    if !values.is_empty() {
                        let update = self
                            .session
                            .prepare(
                                "UPDATE dialogs SET folder_id = ?
                                 WHERE app_id = ? AND owner_user_id = ? AND peer_type = ? AND peer_id = ?",
                            )
                            .await
                            .map_err(|error| RepositoryError::Query(error.to_string()))?;
                        let mut batch = Batch::new(BatchType::Logged);
                        for _ in &values {
                            batch.append_statement(update.clone());
                        }
                        self.session
                            .batch(&batch, values)
                            .await
                            .map_err(|error| RepositoryError::Query(error.to_string()))?;
                    }
                    Ok(ordered_folder_snapshots(edits, &snapshots))
                })
            },
        )
        .map_err(map_repo_error)
    }

    fn update_dialog_fields(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
        unread_count: Option<i32>,
        read_inbox_max: Option<i64>,
        pts: Option<i64>,
        folder_id: Option<i32>,
    ) -> ProtocolResult<()> {
        self.observe_slow_query("dialog_repository.scylladb.update_dialog_fields", || {
            block_on_dialog(async move {
                if let Some(mut dialog) = self.get_dialog_async(app_id, peer_type, peer_id).await? {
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
                    self.upsert_dialog_async(&dialog).await?;
                }
                Ok(())
            })
        })
        .map_err(map_repo_error)
    }

    fn delete_dialog(&self, app_id: i64, peer_type: &str, peer_id: i64) -> ProtocolResult<()> {
        self.observe_slow_query("dialog_repository.scylladb.delete_dialog", || block_on_dialog(async move {
            let dialog = self.get_dialog_async(app_id, peer_type, peer_id).await?;
            if let Some(dialog) = dialog {
                let owner_storage_key = owner_to_storage_key(dialog.owner_user_id);
                self.session
                    .query_unpaged(
                        "UPDATE dialogs SET deleted_at = ?, updated_at = ? \
                            WHERE app_id = ? AND owner_user_id = ? AND peer_type = ? AND peer_id = ?",
                        (Utc::now(), Utc::now(), app_id, owner_storage_key, peer_type, peer_id),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
            }
            Ok(())
        }))
        .map_err(map_repo_error)
    }

    fn delete_dialog_for_owner(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
    ) -> ProtocolResult<()> {
        self.observe_slow_query("dialog_repository.scylladb.delete_dialog_for_owner", || {
        if peer_type != "user" {
            return block_on_dialog(async move {
                let dialog = self.get_dialog_async(app_id, peer_type, peer_id).await?;
                if let Some(dialog) = dialog {
                    let now = Utc::now();
                    let owner_storage_key = owner_to_storage_key(dialog.owner_user_id);
                    self.session
                        .query_unpaged(
                            "UPDATE dialogs SET deleted_at = ?, updated_at = ? \
                                WHERE app_id = ? AND owner_user_id = ? AND peer_type = ? AND peer_id = ?",
                            (now, now, app_id, owner_storage_key, peer_type, peer_id),
                        )
                        .await
                        .map_err(|e| RepositoryError::Query(e.to_string()))?;
                }
                Ok(())
            });
        }

        block_on_dialog(async move {
            self.init_schema().await?;
            let now = Utc::now();
            let exact_dialog = self
                .get_dialog_for_owner_async(app_id, owner_user_id, peer_type, peer_id)
                .await?;
            if exact_dialog.is_some() {
                let owner_storage_key = owner_to_storage_key(owner_user_id);
                self.session
                    .query_unpaged(
                        "UPDATE dialogs SET deleted_at = ?, updated_at = ? \
                            WHERE app_id = ? AND owner_user_id = ? AND peer_type = ? AND peer_id = ?",
                        (now, now, app_id, owner_storage_key, peer_type, peer_id),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
                return Ok(());
            }

            if owner_user_id.is_some() {
                self.session
                    .query_unpaged(
                        "UPDATE dialogs SET deleted_at = ?, updated_at = ? \
                            WHERE app_id = ? AND owner_user_id = ? AND peer_type = ? AND peer_id = ?",
                        (
                            now,
                            now,
                            app_id,
                            SHARED_DIALOG_OWNER_SENTINEL,
                            peer_type,
                            peer_id,
                        ),
                    )
                    .await
                    .map_err(|e| RepositoryError::Query(e.to_string()))?;
            }
            Ok(())
        })
        })
        .map_err(map_repo_error)
    }

    fn get_next_pinned_order(&self, app_id: i64) -> ProtocolResult<i32> {
        self.observe_slow_query("dialog_repository.scylladb.get_next_pinned_order", || {
            block_on_dialog(async move {
                let dialogs = self.clone().load_all_dialogs_by_app(app_id).await?;
                let next = dialogs
                    .iter()
                    .filter_map(|d| d.pinned_order)
                    .max()
                    .unwrap_or(0)
                    + 1;
                Ok(next)
            })
        })
        .map_err(map_repo_error)
    }

    fn count_dialogs(&self, app_id: i64) -> ProtocolResult<i64> {
        self.observe_slow_query("dialog_repository.scylladb.count_dialogs", || {
            block_on_dialog(async move {
                let dialogs = self.clone().load_all_dialogs_by_app(app_id).await?;
                Ok(dialogs.len() as i64)
            })
        })
        .map_err(map_repo_error)
    }
}
