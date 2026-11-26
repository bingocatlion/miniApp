//! Shared fixture of the send-path PostgreSQL tests (AB-H-23/24): a fully migrated throwaway database, the
//! production wiring (Diesel repositories, `UpdatesManager` on the Diesel updates backend with `FollowStorage`
//! counters), constructors for every send handler, row counters and `BEFORE INSERT` failure injection.
//! Include with `#[path = "support/pg_test_db.rs"] mod pg_test_db;` before `#[path = "support/send_fixture.rs"]`.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use diesel::connection::SimpleConnection;
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::sql_types::BigInt;
use diesel::{PgConnection, QueryableByName, RunQueryDsl};
use im_protocol::protocol::ApiMethodId;
use im_protocol::protocol::{
    input_peer, InputPeer, InputPeerChannelCtor, InputPeerChatCtor, InputPeerUserCtor,
};
use im_protocol::RpcContext;
use mp_server::db::DbPool;
use mp_server::messaging::message_ops_handlers::{
    MessagesForwardMessagesHandler, MessagesSendMediaHandler, MessagesSendMessageHandler,
    MessagesSendMultiMediaHandler, MessagesSendScreenshotNotificationHandler,
};
use mp_server::messaging::update_state::UpdateStateManager;
use mp_server::repository::diesel_impl::{
    DieselChatParticipantRepository, DieselDialogRepository, DieselFeedInteractionRepository,
    DieselMessageRepository,
};
use mp_server::repository::{
    AdminLogEventEntity, AdminLogRepository, ChatParticipantRepository, NewAdminLogEventEntity,
    NewChatParticipantEntity, PagedResult, Pagination, ParticipantRole, RepositoryError,
};
use mp_server::updates::config::{UpdatesConfig, UpdatesStorageBackend};
use mp_server::updates::manager::UpdatesManager;

use super::pg_test_db;

/// `DATABASE_URL` is process-global and read by the updates runtime factory; fixtures set it one at a time.
static ENV_GATE: Mutex<()> = Mutex::new(());

pub const SENDER: i64 = 11;
pub const OTHER_SENDER: i64 = 12;
pub const RECIPIENT: i64 = 30;

/// The admin log is best-effort in every send handler; this one refuses every write.
pub struct NoAdminLog;

#[async_trait::async_trait]
impl AdminLogRepository for NoAdminLog {
    async fn create(
        &self,
        _event: NewAdminLogEventEntity,
    ) -> Result<AdminLogEventEntity, RepositoryError> {
        Err(RepositoryError::Validation(
            "admin log not used in this test".into(),
        ))
    }

    async fn list_by_peer(
        &self,
        _peer_id: i64,
        _peer_type: &str,
        _pagination: Pagination,
    ) -> Result<PagedResult<AdminLogEventEntity>, RepositoryError> {
        Err(RepositoryError::Validation(
            "admin log not used in this test".into(),
        ))
    }
}

#[derive(QueryableByName)]
struct N {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

/// One migrated database with the production send wiring.
pub struct Fixture {
    pub pool: DbPool,
    pub manager: Arc<UpdatesManager>,
    pub app_id: i64,
}

impl Fixture {
    /// Creates the database and the Diesel `UpdatesManager` on it.
    pub fn new(label: &str) -> Self {
        Self::with_database_url(label).0
    }

    /// Also returns the URL for readers using a distinct database role.
    pub fn with_database_url(label: &str) -> (Self, String) {
        let url = pg_test_db::fresh_database_url(label);
        let pool: DbPool = Pool::builder()
            .max_size(12)
            .min_idle(Some(0))
            .build(ConnectionManager::<PgConnection>::new(url.clone()))
            .expect("pool");
        let manager = {
            let _env = ENV_GATE.lock().unwrap_or_else(|p| p.into_inner());
            std::env::set_var("DATABASE_URL", &url);
            Arc::new(UpdatesManager::with_config(
                Arc::new(UpdateStateManager::new()),
                UpdatesConfig {
                    storage_backend: UpdatesStorageBackend::Diesel,
                    ..UpdatesConfig::default()
                },
            ))
        };
        let fixture = Self {
            pool,
            manager,
            app_id: mp_server::config::get_default_app_id(),
        };
        (fixture, url)
    }

    fn admin_log(&self) -> Arc<dyn AdminLogRepository + Send + Sync> {
        Arc::new(NoAdminLog)
    }

    fn chat_participants(&self) -> Arc<dyn ChatParticipantRepository> {
        Arc::new(DieselChatParticipantRepository::new(self.pool.clone()))
    }

    pub fn send_message_handler(&self) -> MessagesSendMessageHandler {
        MessagesSendMessageHandler::new_with_manager(
            self.admin_log(),
            Arc::clone(&self.manager),
            Arc::new(DieselMessageRepository::new(self.pool.clone())),
            Arc::new(DieselDialogRepository::new(self.pool.clone())),
            self.chat_participants(),
        )
    }

    pub fn send_media_handler(&self) -> MessagesSendMediaHandler {
        MessagesSendMediaHandler::new_with_manager_and_chat_participants(
            self.admin_log(),
            Arc::clone(&self.manager),
            Arc::new(DieselFeedInteractionRepository::new(self.pool.clone())),
            Arc::new(DieselMessageRepository::new(self.pool.clone())),
            Arc::new(DieselDialogRepository::new(self.pool.clone())),
            self.chat_participants(),
        )
    }

    pub fn send_multi_media_handler(&self) -> MessagesSendMultiMediaHandler {
        MessagesSendMultiMediaHandler::new_with_manager_and_chat_participants(
            self.admin_log(),
            Arc::clone(&self.manager),
            Arc::new(DieselFeedInteractionRepository::new(self.pool.clone())),
            Arc::new(DieselMessageRepository::new(self.pool.clone())),
            Arc::new(DieselDialogRepository::new(self.pool.clone())),
            self.chat_participants(),
        )
    }

    pub fn forward_handler(&self) -> MessagesForwardMessagesHandler {
        MessagesForwardMessagesHandler::new_with_manager(
            self.admin_log(),
            Arc::clone(&self.manager),
            Arc::new(DieselFeedInteractionRepository::new(self.pool.clone())),
            Arc::new(DieselMessageRepository::new(self.pool.clone())),
            Arc::new(DieselDialogRepository::new(self.pool.clone())),
        )
    }

    pub fn screenshot_handler(&self) -> MessagesSendScreenshotNotificationHandler {
        MessagesSendScreenshotNotificationHandler::new_with_manager(
            self.admin_log(),
            Arc::clone(&self.manager),
            Arc::new(DieselMessageRepository::new(self.pool.clone())),
            Arc::new(DieselDialogRepository::new(self.pool.clone())),
            self.chat_participants(),
        )
    }

    pub fn exec(&self, sql: &str) {
        self.pool
            .get()
            .expect("conn")
            .batch_execute(sql)
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    pub fn count(&self, sql: &str) -> i64 {
        diesel::sql_query(sql)
            .get_result::<N>(&mut self.pool.get().expect("conn"))
            .expect(sql)
            .n
    }

    pub fn messages(&self) -> i64 {
        self.count("SELECT count(*)::bigint AS n FROM protocol_messages")
    }

    pub fn pts_rows(&self, user_id: i64) -> i64 {
        self.count(&format!(
            "SELECT count(*)::bigint AS n FROM pts_messages WHERE user_id = {user_id}"
        ))
    }

    pub fn all_pts_rows(&self) -> i64 {
        self.count("SELECT count(*)::bigint AS n FROM pts_messages")
    }

    pub fn channel_rows(&self) -> i64 {
        self.count("SELECT count(*)::bigint AS n FROM channel_pts_messages")
    }

    pub fn highest_counter(&self) -> i64 {
        self.count("SELECT coalesce(max(counter_value), 0)::bigint AS n FROM pts_counters")
    }

    pub fn outbox(&self) -> i64 {
        self.count("SELECT count(*)::bigint AS n FROM domain_outbox WHERE event_type = 'im.message.accepted'")
    }

    /// Events on the in-memory bus (pushes and write events published by the send).
    pub fn published(&self) -> usize {
        self.manager
            .event_bus_consumer()
            .and_then(|c| c.pending_events_len())
            .expect("in-memory event bus")
    }

    /// `BEFORE INSERT` trigger on `table` that raises when `condition` (over `NEW`) holds.
    pub fn fail_inserts(&self, table: &str, condition: &str) {
        self.exec(&format!(
            "CREATE OR REPLACE FUNCTION mp_test_fail_{table}() RETURNS trigger LANGUAGE plpgsql AS $$ \
             BEGIN IF {condition} THEN RAISE EXCEPTION 'injected failure on {table}'; END IF; RETURN NEW; END $$; \
             CREATE TRIGGER mp_test_fail_{table} BEFORE INSERT ON {table} FOR EACH ROW EXECUTE FUNCTION mp_test_fail_{table}();"
        ));
    }

    /// RPC context of `user_id` calling `method`.
    pub fn context(&self, user_id: i64, method: ApiMethodId) -> RpcContext {
        RpcContext::builder()
            .connection_id(format!("conn-{user_id}"))
            .session_id(1)
            .device_id(1)
            .user_id(Some(user_id))
            .app_id(Some(self.app_id))
            .request_id(1)
            .method_id(method as i32)
            .build()
    }

    /// Creates a chat with `members` and returns its id.
    pub fn create_chat_with_members(&self, members: &[i64]) -> i64 {
        let chat = self.count(&format!(
            "INSERT INTO chats (title, chat_type, creator_id, max_participants, app_id, pts) \
             VALUES ('g', 'private', {SENDER}, 200, {}, 0) RETURNING id AS n",
            self.app_id
        ));
        let repo = DieselChatParticipantRepository::new(self.pool.clone());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("rt");
        for user_id in members {
            rt.block_on(repo.add_for_app(
                self.app_id,
                NewChatParticipantEntity {
                    chat_id: chat,
                    user_id: *user_id,
                    role: ParticipantRole::Member,
                    inviter_id: None,
                },
            ))
            .expect("add member");
        }
        chat
    }
}

pub fn user_peer(user_id: i64) -> InputPeer {
    InputPeer {
        kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
            user_id,
            access_hash: 0,
            app_id: None,
        })),
    }
}

pub fn chat_peer(chat_id: i64) -> InputPeer {
    InputPeer {
        kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
            chat_id,
            app_id: None,
        })),
    }
}

pub fn channel_peer(channel_id: i64) -> InputPeer {
    InputPeer {
        kind: Some(input_peer::Kind::InputPeerChannel(InputPeerChannelCtor {
            channel_id,
            access_hash: 0,
            app_id: None,
        })),
    }
}
