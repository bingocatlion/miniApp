//! Diesel Dialog Repository 实现
//!
//! 提供对话（Dialogs）的 PostgreSQL/MySQL/SQLite Diesel 实现。
//! 使用 dialogs 表（composite PK: app_id, owner_user_id, peer_type, peer_id）。

use chrono::Utc;
use diesel::prelude::*;
use std::collections::HashMap;
use uuid::Uuid;

use crate::db::DbPool;
use crate::repository::dialog_repository::{
    dialog_repository_slow_query_threshold, log_dialog_repository_slow_operation,
    paginate_dialog_list, sort_dialog_list, DialogData, DialogRepository, EnvelopeDmRead,
    FolderEdit,
};
use crate::repository::{diesel_impl::TenantTx, RepositoryError};
use crate::schema::dialogs;
use im_protocol::{
    protocol::{
        MessagesGetDialogsRequest, MessagesGetDialogsResponse, MessagesGetPeerDialogsResponse,
        StateEntry,
    },
    ProtocolError, ProtocolResult,
};

use crate::repository::AuthSessionScope;
use mp_im::envelope::dialog_pin;
use mp_im::envelope::dialogs as envelope_dialogs;
use mp_im::envelope::rpc::read_receipt::mark_dm_read_with_pool;
use mp_im::routing::dialog_state::folders::{final_folder_edits, ordered_folder_snapshots};
// ─── Row 定义 ──────────────────────────────────────────────────────────────

/// Stored owner of a conversation-wide (shared chat/channel) dialog: upstream wrote NULL, ab_im.dialogs.owner_user_id
/// is NOT NULL (S4-C10) and stores 0, the value upstream's unique identity index already folded NULL to.
const SHARED_DIALOG_OWNER: i64 = 0;

/// Domain owner (`None` = shared dialog) -> stored owner column value.
fn owner_to_db(owner_user_id: Option<i64>) -> i64 {
    owner_user_id.unwrap_or(SHARED_DIALOG_OWNER)
}

/// Stored owner column value -> domain owner.
fn owner_from_db(owner_user_id: i64) -> Option<i64> {
    (owner_user_id != SHARED_DIALOG_OWNER).then_some(owner_user_id)
}

#[derive(Debug, Clone, Queryable)]
struct DialogRow {
    pub app_id: i64,
    pub owner_user_id: i64,
    pub peer_type: String,
    pub peer_id: i64,
    pub top_message: i64,
    pub read_inbox_max: i64,
    pub unread_count: i32,
    pub pts: i64,
    pub folder_id: i32,
    pub pinned_order: Option<i32>,
    pub notify_settings: Option<serde_json::Value>,
    pub notify_settings_from: Option<i64>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub deleted_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// Columns of [`DialogRow`]: explicit so reads ignore the ab_im tenant_id column (S4-C02, derived by
/// ab_im.derive_tenant_id()) and keep working on the upstream shape.
type DialogColumns = (
    dialogs::app_id,
    dialogs::owner_user_id,
    dialogs::peer_type,
    dialogs::peer_id,
    dialogs::top_message,
    dialogs::read_inbox_max,
    dialogs::unread_count,
    dialogs::pts,
    dialogs::folder_id,
    dialogs::pinned_order,
    dialogs::notify_settings,
    dialogs::notify_settings_from,
    dialogs::created_at,
    dialogs::updated_at,
    dialogs::deleted_at,
);
const DIALOG_COLUMNS: DialogColumns = (
    dialogs::app_id,
    dialogs::owner_user_id,
    dialogs::peer_type,
    dialogs::peer_id,
    dialogs::top_message,
    dialogs::read_inbox_max,
    dialogs::unread_count,
    dialogs::pts,
    dialogs::folder_id,
    dialogs::pinned_order,
    dialogs::notify_settings,
    dialogs::notify_settings_from,
    dialogs::created_at,
    dialogs::updated_at,
    dialogs::deleted_at,
);

impl From<DialogRow> for DialogData {
    fn from(row: DialogRow) -> Self {
        Self {
            app_id: row.app_id,
            owner_user_id: owner_from_db(row.owner_user_id),
            peer_type: row.peer_type,
            peer_id: row.peer_id,
            top_message: row.top_message,
            read_inbox_max: row.read_inbox_max,
            unread_count: row.unread_count,
            pts: row.pts,
            folder_id: row.folder_id,
            pinned_order: row.pinned_order,
            notify_settings: row.notify_settings,
            notify_settings_from: row.notify_settings_from,
            updated_at: row.updated_at.timestamp(),
        }
    }
}

#[derive(Debug, Clone, Insertable, AsChangeset)]
#[diesel(table_name = dialogs)]
struct UpsertDialogRow {
    pub app_id: i64,
    pub owner_user_id: i64,
    pub peer_type: String,
    pub peer_id: i64,
    pub top_message: i64,
    pub read_inbox_max: i64,
    pub unread_count: i32,
    pub pts: i64,
    pub folder_id: i32,
    pub pinned_order: Option<i32>,
    pub notify_settings: Option<serde_json::Value>,
    pub notify_settings_from: Option<i64>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl From<&DialogData> for UpsertDialogRow {
    fn from(data: &DialogData) -> Self {
        Self {
            app_id: data.app_id,
            owner_user_id: owner_to_db(data.owner_user_id),
            peer_type: data.peer_type.clone(),
            peer_id: data.peer_id,
            top_message: data.top_message,
            read_inbox_max: data.read_inbox_max,
            unread_count: data.unread_count,
            pts: data.pts,
            folder_id: data.folder_id,
            pinned_order: data.pinned_order,
            notify_settings: data.notify_settings.clone(),
            notify_settings_from: data.notify_settings_from,
            updated_at: dialog_updated_at(data.updated_at),
        }
    }
}

// ─── Repository 实现 ──────────────────────────────────────────────────────

fn pool_err(e: RepositoryError) -> ProtocolError {
    ProtocolError::InternalError(format!("dialog pool: {}", e))
}

fn dialog_updated_at(timestamp: i64) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::<chrono::Utc>::from_timestamp(timestamp, 0).unwrap_or_else(Utc::now)
}

/// Changes the rank alone, preferring the exact owner and falling back for historical private rows.
fn write_pin_for_owner(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    app_id: i64,
    owner_user_id: Option<i64>,
    peer_type: &str,
    peer_id: i64,
    pinned_order: Option<i32>,
) -> Result<(), RepositoryError> {
    let now = crate::db_types::as_db_time(Utc::now());
    let mut update = |owner| {
        diesel::update(
            dialogs::table
                .filter(dialogs::tenant_id.eq(tenant_id))
                .filter(dialogs::app_id.eq(app_id))
                .filter(dialogs::owner_user_id.eq(owner))
                .filter(dialogs::peer_type.eq(peer_type))
                .filter(dialogs::peer_id.eq(peer_id))
                .filter(dialogs::deleted_at.is_null()),
        )
        .set((
            dialogs::pinned_order.eq(pinned_order),
            dialogs::updated_at.eq(now),
        ))
        .execute(conn)
    };
    let affected = update(owner_to_db(owner_user_id))?;
    if affected == 0 && peer_type == "user" && owner_user_id.is_some() {
        update(SHARED_DIALOG_OWNER)?;
    }
    Ok(())
}

/// Changes the folder alone and returns the exact snapshot selected for Updates.
fn write_folder_for_owner(
    conn: &mut PgConnection,
    tenant_id: Uuid,
    app_id: i64,
    caller_id: i64,
    edit: FolderEdit,
) -> Result<Option<DialogData>, RepositoryError> {
    let (peer_type, peer_id) = edit.key.storage_peer();
    let owner = edit.key.owner(caller_id);
    let mut update = |owner_key| {
        diesel::update(
            dialogs::table
                .filter(dialogs::tenant_id.eq(tenant_id))
                .filter(dialogs::app_id.eq(app_id))
                .filter(dialogs::owner_user_id.eq(owner_key))
                .filter(dialogs::peer_type.eq(peer_type))
                .filter(dialogs::peer_id.eq(peer_id))
                .filter(dialogs::deleted_at.is_null()),
        )
        .set(dialogs::folder_id.eq(edit.folder_id))
        .returning(DIALOG_COLUMNS)
        .get_result::<DialogRow>(conn)
        .optional()
    };
    let snapshot = update(owner_to_db(owner))?;
    if snapshot.is_none() && owner.is_some() {
        update(SHARED_DIALOG_OWNER)?;
    }
    Ok(snapshot.map(Into::into))
}

pub struct DieselDialogRepository {
    pool: DbPool,
}

impl DieselDialogRepository {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }

    /// Pins the app's tenant on the connection used for this dialog operation.
    fn with_app<T>(
        &self,
        app_id: i64,
        operation: impl FnOnce(&mut PgConnection, Uuid) -> Result<T, RepositoryError>,
    ) -> ProtocolResult<T> {
        let mut conn = self
            .pool
            .get()
            .map_err(|error| pool_err(RepositoryError::Connection(error.to_string())))?;
        TenantTx::run_for_app(&mut conn, app_id, operation)
            .map_err(|error| ProtocolError::InternalError(format!("dialog db: {error}")))
    }

    fn observe_slow_query<T>(
        &self,
        op_name: &'static str,
        op: impl FnOnce() -> ProtocolResult<T>,
    ) -> ProtocolResult<T> {
        let started_at = std::time::Instant::now();
        let result = op();
        log_dialog_repository_slow_operation(
            "diesel",
            op_name,
            started_at.elapsed(),
            dialog_repository_slow_query_threshold(),
        );
        result
    }
}

/// Converts expected pin request failures without exposing database errors to the client.
fn envelope_pin_error(scope: &AuthSessionScope, error: RepositoryError) -> ProtocolError {
    if let RepositoryError::Validation(reason) = &error {
        let code = match reason.as_str() {
            "SYNC_BASELINE_REQUIRED" => Some(428),
            "IM_DIALOG_FOLDER_UNAVAILABLE" | "IM_PIN_ORDER_MIXED_DIALOGS" => Some(409),
            "IM_PIN_ORDER_TOO_LARGE" => Some(400),
            _ => None,
        };
        if let Some(code) = code {
            return ProtocolError::RpcError {
                code,
                message: reason.clone(),
            };
        }
    }
    tracing::warn!(app_id = scope.app_id, %error, "canonical dialog pin transaction failed");
    ProtocolError::RpcError {
        code: 503,
        message: "IM_STATE_WRITE_UNAVAILABLE".into(),
    }
}

/// Maps snapshot errors without returning storage details across the RPC boundary.
fn envelope_snapshot_error(scope: &AuthSessionScope, error: RepositoryError) -> ProtocolError {
    match error {
        RepositoryError::Validation(message) if message == "LIMIT_INVALID" => {
            ProtocolError::RpcError { code: 400, message }
        }
        error => {
            tracing::warn!(app_id = scope.app_id, %error, "Wire2 dialog snapshot unavailable");
            ProtocolError::RpcError {
                code: 503,
                message: "IM_DIALOG_SNAPSHOT_UNAVAILABLE".into(),
            }
        }
    }
}

impl DialogRepository for DieselDialogRepository {
    /// Reads the negotiated Wire2 page through the authenticated account's IM connection.
    fn read_envelope_dialog_page(
        &self,
        scope: &AuthSessionScope,
        request: &MessagesGetDialogsRequest,
    ) -> ProtocolResult<Option<MessagesGetDialogsResponse>> {
        self.pool
            .get()
            .map_err(RepositoryError::from)
            .and_then(|mut conn| {
                Ok(envelope_dialogs::read_dialog_page(
                    &mut conn, scope, request,
                )?)
            })
            .map(Some)
            .map_err(|error| envelope_snapshot_error(scope, error))
    }

    /// Reads a targeted snapshot over the same scoped connection as the list page.
    fn read_envelope_peer_dialogs(
        &self,
        scope: &AuthSessionScope,
        peer_ids: &[i64],
        push_ref: Option<Uuid>,
    ) -> ProtocolResult<Option<MessagesGetPeerDialogsResponse>> {
        self.pool
            .get()
            .map_err(RepositoryError::from)
            .and_then(|mut conn| {
                Ok(envelope_dialogs::read_peer_dialogs(
                    &mut conn, scope, peer_ids, push_ref,
                )?)
            })
            .map(Some)
            .map_err(|error| envelope_snapshot_error(scope, error))
    }

    /// Commits the dialog receipt and its account updates on the serving IM pool.
    fn mark_envelope_dm_read(
        &self,
        scope: &AuthSessionScope,
        peer_id: i64,
        max_conv_seq: i64,
    ) -> ProtocolResult<Option<EnvelopeDmRead>> {
        mark_dm_read_with_pool(&self.pool, scope, peer_id, max_conv_seq).map(Some)
    }

    /// Commits the pin and its SEQ through the same tenant-scoped connection.
    fn set_envelope_dm_pinned(
        &self,
        scope: &AuthSessionScope,
        peer_id: i64,
        pinned: bool,
    ) -> ProtocolResult<Option<StateEntry>> {
        let entry = self
            .pool
            .get()
            .map_err(|error| RepositoryError::Connection(error.to_string()))
            .and_then(|mut conn| {
                Ok(dialog_pin::set_dm_pinned(
                    &mut conn, scope, peer_id, pinned,
                )?)
            })
            .map_err(|error| envelope_pin_error(scope, error))?;
        tracing::debug!(
            app_id = scope.app_id,
            user_id = scope.user_id,
            peer_id,
            pinned,
            seq = entry.as_ref().map(|entry| entry.seq),
            "finished canonical dialog pin transaction"
        );
        Ok(entry)
    }

    /// Commits the canonical folder order and all its changed ranks before returning their entries.
    fn reorder_envelope_dm_pins(
        &self,
        scope: &AuthSessionScope,
        folder_id: i32,
        peer_ids: &[i64],
        contains_other_peers: bool,
        force: bool,
    ) -> ProtocolResult<Option<Vec<StateEntry>>> {
        let entries = self
            .pool
            .get()
            .map_err(RepositoryError::from)
            .and_then(|mut conn| {
                Ok(dialog_pin::reorder_dm_pins(
                    &mut conn,
                    scope,
                    folder_id,
                    peer_ids,
                    contains_other_peers,
                    force,
                )?)
            })
            .map_err(|error| envelope_pin_error(scope, error))?;
        tracing::debug!(
            app_id = scope.app_id,
            user_id = scope.user_id,
            folder_id,
            requested = peer_ids.len(),
            force,
            entries = entries.as_ref().map(Vec::len),
            "finished canonical dialog reorder transaction"
        );
        Ok(entries)
    }

    fn upsert_dialog(&self, dialog: &DialogData) -> ProtocolResult<()> {
        self.observe_slow_query("dialog_repository.diesel.upsert_dialog", || {
            self.with_app(dialog.app_id, |conn, tenant_id| {
                let row = UpsertDialogRow::from(dialog);
                let affected = diesel::update(
                    dialogs::table
                        .filter(dialogs::tenant_id.eq(tenant_id))
                        .filter(dialogs::app_id.eq(dialog.app_id))
                        .filter(dialogs::owner_user_id.eq(owner_to_db(dialog.owner_user_id)))
                        .filter(dialogs::peer_type.eq(&dialog.peer_type))
                        .filter(dialogs::peer_id.eq(dialog.peer_id)),
                )
                .set(row.clone())
                .execute(conn)?;
                if affected == 0 {
                    diesel::insert_into(dialogs::table)
                        .values(row)
                        .execute(conn)?;
                }
                Ok(())
            })
        })
    }

    fn get_dialog(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
    ) -> ProtocolResult<Option<DialogData>> {
        self.observe_slow_query("dialog_repository.diesel.get_dialog", || {
            self.with_app(app_id, |conn, tenant_id| {
                let row: Option<DialogRow> = dialogs::table
                    .select(DIALOG_COLUMNS)
                    .filter(dialogs::tenant_id.eq(tenant_id))
                    .filter(dialogs::app_id.eq(app_id))
                    .filter(dialogs::peer_type.eq(peer_type))
                    .filter(dialogs::peer_id.eq(peer_id))
                    .filter(dialogs::deleted_at.is_null())
                    .first(conn)
                    .optional()?;
                Ok(row.map(Into::into))
            })
        })
    }

    fn get_dialog_for_owner(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
    ) -> ProtocolResult<Option<DialogData>> {
        self.observe_slow_query("dialog_repository.diesel.get_dialog_for_owner", || {
            self.with_app(app_id, |conn, tenant_id| {
                let row: Option<DialogRow> = dialogs::table
                    .select(DIALOG_COLUMNS)
                    .filter(dialogs::tenant_id.eq(tenant_id))
                    .filter(dialogs::app_id.eq(app_id))
                    .filter(dialogs::owner_user_id.eq(owner_to_db(owner_user_id)))
                    .filter(dialogs::peer_type.eq(peer_type))
                    .filter(dialogs::peer_id.eq(peer_id))
                    .filter(dialogs::deleted_at.is_null())
                    .first(conn)
                    .optional()?;
                Ok(row.map(Into::into))
            })
        })
    }

    fn get_pinned_dialogs(&self, app_id: i64, limit: i32) -> ProtocolResult<Vec<DialogData>> {
        self.observe_slow_query("dialog_repository.diesel.get_pinned_dialogs", || {
            self.with_app(app_id, |conn, tenant_id| {
                let rows: Vec<DialogRow> = dialogs::table
                    .select(DIALOG_COLUMNS)
                    .filter(dialogs::tenant_id.eq(tenant_id))
                    .filter(dialogs::app_id.eq(app_id))
                    .filter(dialogs::pinned_order.is_not_null())
                    .filter(dialogs::deleted_at.is_null())
                    .order(dialogs::pinned_order.asc())
                    .limit(limit as i64)
                    .load(conn)?;
                Ok(rows.into_iter().map(Into::into).collect())
            })
        })
    }

    fn list_all_dialogs_for_owner(
        &self,
        app_id: i64,
        owner_user_id: i64,
        offset: i32,
        limit: i32,
    ) -> ProtocolResult<Vec<DialogData>> {
        self.observe_slow_query(
            "dialog_repository.diesel.list_all_dialogs_for_owner",
            || {
                self.with_app(app_id, |conn, tenant_id| {
                    let rows: Vec<DialogRow> = dialogs::table
                        .select(DIALOG_COLUMNS)
                        .filter(dialogs::tenant_id.eq(tenant_id))
                        .filter(dialogs::app_id.eq(app_id))
                        .filter(
                            dialogs::owner_user_id
                                .eq(owner_user_id)
                                .or(dialogs::owner_user_id
                                    .eq(SHARED_DIALOG_OWNER)
                                    .and(dialogs::peer_type.ne("user"))),
                        )
                        .filter(dialogs::deleted_at.is_null())
                        .load(conn)?;
                    Ok(paginate_dialog_list(
                        rows.into_iter().map(Into::into).collect(),
                        offset,
                        limit,
                    ))
                })
            },
        )
    }

    fn list_dialogs_by_folder(
        &self,
        app_id: i64,
        folder_id: i32,
        limit: i32,
    ) -> ProtocolResult<Vec<DialogData>> {
        self.observe_slow_query("dialog_repository.diesel.list_dialogs_by_folder", || {
            self.with_app(app_id, |conn, tenant_id| {
                let rows: Vec<DialogRow> = dialogs::table
                    .select(DIALOG_COLUMNS)
                    .filter(dialogs::tenant_id.eq(tenant_id))
                    .filter(dialogs::app_id.eq(app_id))
                    .filter(dialogs::folder_id.eq(folder_id))
                    .filter(dialogs::deleted_at.is_null())
                    .load(conn)?;
                let mut dialogs: Vec<DialogData> = rows.into_iter().map(Into::into).collect();
                sort_dialog_list(&mut dialogs);
                if limit > 0 && dialogs.len() > limit as usize {
                    dialogs.truncate(limit as usize);
                }
                Ok(dialogs)
            })
        })
    }

    fn list_all_dialogs(
        &self,
        app_id: i64,
        offset: i32,
        limit: i32,
    ) -> ProtocolResult<Vec<DialogData>> {
        self.observe_slow_query("dialog_repository.diesel.list_all_dialogs", || {
            self.with_app(app_id, |conn, tenant_id| {
                let rows: Vec<DialogRow> = dialogs::table
                    .select(DIALOG_COLUMNS)
                    .filter(dialogs::tenant_id.eq(tenant_id))
                    .filter(dialogs::app_id.eq(app_id))
                    .filter(dialogs::deleted_at.is_null())
                    .load(conn)?;
                Ok(paginate_dialog_list(
                    rows.into_iter().map(Into::into).collect(),
                    offset,
                    limit,
                ))
            })
        })
    }

    fn update_pinned_order(
        &self,
        app_id: i64,
        peer_type: &str,
        peer_id: i64,
        pinned_order: Option<i32>,
    ) -> ProtocolResult<()> {
        self.observe_slow_query("dialog_repository.diesel.update_pinned_order", || {
            self.with_app(app_id, |conn, tenant_id| {
                diesel::update(
                    dialogs::table
                        .filter(dialogs::tenant_id.eq(tenant_id))
                        .filter(dialogs::app_id.eq(app_id))
                        .filter(dialogs::peer_type.eq(peer_type))
                        .filter(dialogs::peer_id.eq(peer_id)),
                )
                .set((
                    dialogs::pinned_order.eq(pinned_order),
                    dialogs::updated_at.eq(crate::db_types::as_db_time(Utc::now())),
                ))
                .execute(conn)?;
                Ok(())
            })
        })
    }

    fn bulk_update_pinned_orders(
        &self,
        app_id: i64,
        updates: Vec<(String, i64, i32)>,
    ) -> ProtocolResult<()> {
        self.observe_slow_query("dialog_repository.diesel.bulk_update_pinned_orders", || {
            self.with_app(app_id, |conn, tenant_id| {
                let now = crate::db_types::as_db_time(Utc::now());
                for (peer_type, peer_id, pinned_order) in &updates {
                    diesel::update(
                        dialogs::table
                            .filter(dialogs::tenant_id.eq(tenant_id))
                            .filter(dialogs::app_id.eq(app_id))
                            .filter(dialogs::peer_type.eq(peer_type))
                            .filter(dialogs::peer_id.eq(*peer_id)),
                    )
                    .set((
                        dialogs::pinned_order.eq(pinned_order),
                        dialogs::updated_at.eq(now),
                    ))
                    .execute(conn)?;
                }
                Ok(())
            })
        })
    }

    /// Updates an exact owner or the established shared group row inside the app transaction.
    fn update_pinned_order_for_owner(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
        pinned_order: Option<i32>,
    ) -> ProtocolResult<()> {
        self.observe_slow_query(
            "dialog_repository.diesel.update_pinned_order_for_owner",
            || {
                self.with_app(app_id, |conn, tenant_id| {
                    write_pin_for_owner(
                        conn,
                        tenant_id,
                        app_id,
                        owner_user_id,
                        peer_type,
                        peer_id,
                        pinned_order,
                    )
                })
            },
        )
    }

    /// Commits an authorized legacy reorder as one tenant-scoped transaction.
    fn bulk_update_pinned_orders_for_owner(
        &self,
        app_id: i64,
        owner_user_id: i64,
        mut updates: Vec<(String, i64, i32)>,
    ) -> ProtocolResult<()> {
        // Lock overlapping rows in the same order without changing their assigned ranks.
        updates.sort_by(|left, right| (&left.0, left.1).cmp(&(&right.0, right.1)));
        self.observe_slow_query(
            "dialog_repository.diesel.bulk_update_pinned_orders_for_owner",
            || {
                self.with_app(app_id, |conn, tenant_id| {
                    for (peer_type, peer_id, rank) in updates {
                        let owner = (peer_type == "user").then_some(owner_user_id);
                        write_pin_for_owner(
                            conn,
                            tenant_id,
                            app_id,
                            owner,
                            &peer_type,
                            peer_id,
                            Some(rank),
                        )?;
                    }
                    Ok(())
                })
            },
        )
    }

    /// Applies the complete folder batch and collects updates before committing the tenant transaction.
    fn move_dialogs_to_folders_for_owner(
        &self,
        app_id: i64,
        caller_id: i64,
        edits: &[FolderEdit],
    ) -> ProtocolResult<Vec<DialogData>> {
        let mut changes = final_folder_edits(edits).collect::<Vec<_>>();
        changes.sort_by_key(|edit| edit.key.storage_peer());
        self.observe_slow_query(
            "dialog_repository.diesel.move_dialogs_to_folders_for_owner",
            || {
                self.with_app(app_id, |conn, tenant_id| {
                    let mut snapshots = HashMap::new();
                    for edit in changes {
                        if let Some(snapshot) =
                            write_folder_for_owner(conn, tenant_id, app_id, caller_id, edit)?
                        {
                            snapshots.insert(edit.key, snapshot);
                        }
                    }
                    Ok(ordered_folder_snapshots(edits, &snapshots))
                })
            },
        )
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
        self.observe_slow_query("dialog_repository.diesel.update_dialog_fields", || {
            self.with_app(app_id, |conn, tenant_id| {
                let target = dialogs::table
                    .filter(dialogs::tenant_id.eq(tenant_id))
                    .filter(dialogs::app_id.eq(app_id))
                    .filter(dialogs::peer_type.eq(peer_type))
                    .filter(dialogs::peer_id.eq(peer_id));
                let now = crate::db_types::as_db_time(Utc::now());

                if let Some(v) = unread_count {
                    diesel::update(target)
                        .set((dialogs::unread_count.eq(v), dialogs::updated_at.eq(now)))
                        .execute(conn)?;
                }
                if let Some(v) = read_inbox_max {
                    diesel::update(target)
                        .set((dialogs::read_inbox_max.eq(v), dialogs::updated_at.eq(now)))
                        .execute(conn)?;
                }
                if let Some(v) = pts {
                    diesel::update(target)
                        .set((dialogs::pts.eq(v), dialogs::updated_at.eq(now)))
                        .execute(conn)?;
                }
                if let Some(v) = folder_id {
                    diesel::update(target)
                        .set((dialogs::folder_id.eq(v), dialogs::updated_at.eq(now)))
                        .execute(conn)?;
                }
                Ok(())
            })
        })
    }

    fn delete_dialog(&self, app_id: i64, peer_type: &str, peer_id: i64) -> ProtocolResult<()> {
        self.observe_slow_query("dialog_repository.diesel.delete_dialog", || {
            self.with_app(app_id, |conn, tenant_id| {
                diesel::update(
                    dialogs::table
                        .filter(dialogs::tenant_id.eq(tenant_id))
                        .filter(dialogs::app_id.eq(app_id))
                        .filter(dialogs::peer_type.eq(peer_type))
                        .filter(dialogs::peer_id.eq(peer_id)),
                )
                .set(dialogs::deleted_at.eq(Some(crate::db_types::as_db_time(Utc::now()))))
                .execute(conn)?;
                Ok(())
            })
        })
    }

    fn delete_dialog_for_owner(
        &self,
        app_id: i64,
        owner_user_id: Option<i64>,
        peer_type: &str,
        peer_id: i64,
    ) -> ProtocolResult<()> {
        self.observe_slow_query("dialog_repository.diesel.delete_dialog_for_owner", || {
            if peer_type != "user" {
                return self.delete_dialog(app_id, peer_type, peer_id);
            }

            self.with_app(app_id, |conn, tenant_id| {
                let target = dialogs::table
                    .filter(dialogs::tenant_id.eq(tenant_id))
                    .filter(dialogs::app_id.eq(app_id))
                    .filter(dialogs::peer_type.eq(peer_type))
                    .filter(dialogs::peer_id.eq(peer_id));
                let now = Some(crate::db_types::as_db_time(Utc::now()));
                let affected = diesel::update(
                    target.filter(dialogs::owner_user_id.eq(owner_to_db(owner_user_id))),
                )
                .set(dialogs::deleted_at.eq(now))
                .execute(conn)?;

                if affected == 0 && owner_user_id.is_some() {
                    diesel::update(target.filter(dialogs::owner_user_id.eq(SHARED_DIALOG_OWNER)))
                        .set(dialogs::deleted_at.eq(now))
                        .execute(conn)?;
                }
                Ok(())
            })
        })
    }

    fn get_next_pinned_order(&self, app_id: i64) -> ProtocolResult<i32> {
        self.observe_slow_query("dialog_repository.diesel.get_next_pinned_order", || {
            self.with_app(app_id, |conn, tenant_id| {
                let max: Option<i32> = dialogs::table
                    .filter(dialogs::tenant_id.eq(tenant_id))
                    .filter(dialogs::app_id.eq(app_id))
                    .filter(dialogs::pinned_order.is_not_null())
                    .filter(dialogs::deleted_at.is_null())
                    .select(diesel::dsl::max(dialogs::pinned_order))
                    .first(conn)?;
                Ok(max.unwrap_or(0) + 1)
            })
        })
    }

    fn count_dialogs(&self, app_id: i64) -> ProtocolResult<i64> {
        self.observe_slow_query("dialog_repository.diesel.count_dialogs", || {
            self.with_app(app_id, |conn, tenant_id| {
                let count: i64 = dialogs::table
                    .filter(dialogs::tenant_id.eq(tenant_id))
                    .filter(dialogs::app_id.eq(app_id))
                    .filter(dialogs::deleted_at.is_null())
                    .count()
                    .first(conn)?;
                Ok(count)
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dialog_repo_type_exists() {
        let name = std::any::type_name::<DieselDialogRepository>();
        assert!(name.contains("DieselDialogRepository"));
    }

    #[test]
    fn test_upsert_row_from_dialog_data() {
        let data = DialogData {
            app_id: 1,
            owner_user_id: None,
            peer_type: "user".to_string(),
            peer_id: 42,
            top_message: 100,
            read_inbox_max: 90,
            unread_count: 5,
            pts: 200,
            folder_id: 0,
            pinned_order: Some(1),
            notify_settings: None,
            notify_settings_from: None,
            updated_at: 0,
        };
        let row = UpsertDialogRow::from(&data);
        assert_eq!(row.app_id, 1);
        assert_eq!(row.owner_user_id, 0, "shared dialog owner is stored as 0");
        assert_eq!(row.peer_type, "user");
        assert_eq!(row.peer_id, 42);
        assert_eq!(row.unread_count, 5);
        assert_eq!(row.pinned_order, Some(1));
    }

    #[test]
    fn test_dialog_row_into_data() {
        let row = DialogRow {
            app_id: 1,
            owner_user_id: 0,
            peer_type: "chat".to_string(),
            peer_id: 99,
            top_message: 50,
            read_inbox_max: 40,
            unread_count: 3,
            pts: 100,
            folder_id: 0,
            pinned_order: None,
            notify_settings: None,
            notify_settings_from: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            deleted_at: None,
        };
        let data: DialogData = row.into();
        assert_eq!(
            data.owner_user_id, None,
            "stored 0 is the shared dialog owner"
        );
        assert_eq!(data.peer_type, "chat");
        assert_eq!(data.peer_id, 99);
        assert_eq!(data.unread_count, 3);
        assert!(data.pinned_order.is_none());
    }
}
