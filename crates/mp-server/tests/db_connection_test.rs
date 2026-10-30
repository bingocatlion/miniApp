//! 数据库连接测试
//!
//! 测试各种数据库后端的连接
//!
//! 运行测试:
//! ```bash
//! # 测试所有数据库后端
//! cargo test --features "diesel-backend,scylla-backend,mongo-backend,analytics-duckdb,analytics-clickhouse" --test db_connection_test -- --nocapture
//!
//! # 单独测试某个后端
//! cargo test --features diesel-backend --test db_connection_test diesel -- --nocapture
//! cargo test --features scylla-backend --test db_connection_test scylla -- --nocapture
//! cargo test --features mongo-backend --test db_connection_test mongo -- --nocapture
//! cargo test --features analytics-duckdb --test db_connection_test duckdb -- --nocapture
//! cargo test --features analytics-clickhouse --test db_connection_test clickhouse -- --nocapture
//! ```

// ========================================
// Diesel / PostgreSQL 测试
// ========================================
#[cfg(feature = "diesel-backend")]
mod diesel_tests {
    #[cfg(feature = "im")]
    /// Binds the configured default protocol app to the UakWeb default tenant when the ab_im alignment
    /// migrations are present (pass B pre-provisions every migration for this target).
    fn bind_default_app(conn: &mut diesel::PgConnection) {
        use diesel::connection::SimpleConnection;
        let app_id = mp_server::config::get_default_app_id();
        conn.batch_execute(&format!(
            "DO $$ BEGIN IF to_regproc('ab_im.legacy_ab_app_id') IS NOT NULL THEN \
               INSERT INTO ab_im.tenant_app_id_mappings (tenant_id, app_id, label, ab_app_id, environment) \
               VALUES ('00000000-0000-0000-0000-000000000001', {app_id}, 'test default app', \
                       ab_im.legacy_ab_app_id('00000000-0000-0000-0000-000000000001', {app_id}), 'sandbox') \
               ON CONFLICT DO NOTHING; END IF; END $$;"
        ))
        .expect("bind default test app");
    }

    use diesel::prelude::*;
    #[cfg(feature = "im")]
    use mp_server::repository::chat_channel_entities::{
        ChannelParticipantRole, ChannelType, ChatType, MatchmakingFilter, MatchmakingStatus,
        NewChannelEntity, NewChannelParticipantEntity, NewChatEntity, NewChatParticipantEntity,
        NewForumTopicEntity, NewMatchmakingEntity, ParticipantRole, PrivacyRuleEntity,
        UpdateMatchmakingEntity,
    };
    #[cfg(feature = "im")]
    use mp_server::repository::chat_channel_traits::ChannelFilter;
    #[cfg(feature = "im")]
    use mp_server::repository::diesel_impl::{
        DieselChannelParticipantRepository, DieselChannelRepository,
        DieselChatParticipantRepository, DieselChatRepository, DieselContactRepository,
        DieselForumTopicRepository, DieselJoinRequestRepository, DieselMatchmakingRepository,
    };
    #[cfg(feature = "im")]
    use mp_server::repository::traits::Pagination;
    #[cfg(feature = "im")]
    use mp_server::repository::{
        ChannelParticipantRepository, ChannelRepository, ChatParticipantRepository, ChatRepository,
        ContactRepository, ForumTopicRepository, JoinRequestRepository, MatchmakingRepository,
    };
    use std::env;

    #[cfg(feature = "im")]
    type ChatChannelRepoBundle = (
        DieselChatRepository,
        DieselChatParticipantRepository,
        DieselChannelRepository,
        DieselChannelParticipantRepository,
        DieselForumTopicRepository,
        mp_server::db::DbPool,
    );

    #[test]
    fn test_diesel_postgres_connection() {
        // 使用环境变量或默认值
        if env::var("DATABASE_URL").is_err() {
            env::set_var(
                "DATABASE_URL",
                "postgres://uakweb:uakweb123@127.0.0.1:5432/uakweb",
            );
        }

        use mp_server::db::establish_connection_pool;

        println!("🔄 Testing PostgreSQL (Diesel) connection...");

        match establish_connection_pool() {
            Ok(pool) => {
                let conn = pool.get();
                match conn {
                    Ok(_) => {
                        println!("✅ PostgreSQL (Diesel) connection successful!");
                        println!("   Pool size: max={}", pool.max_size());
                        assert!(true);
                    }
                    Err(e) => {
                        println!("❌ PostgreSQL (Diesel) connection failed: {:?}", e);
                        assert!(false, "PostgreSQL connection should succeed");
                    }
                }
            }
            Err(e) => {
                println!("⚠️ Skipping PostgreSQL connection test: {}", e);
            }
        }
    }

    #[cfg(feature = "im")]
    fn try_get_join_request_repo() -> Option<(DieselJoinRequestRepository, mp_server::db::DbPool)> {
        if env::var("DATABASE_URL").is_err() {
            env::set_var(
                "DATABASE_URL",
                "postgres://uakweb:uakweb123@127.0.0.1:5432/uakweb",
            );
        }

        let pool = match mp_server::db::establish_connection_pool() {
            Ok(pool) => pool,
            Err(e) => {
                println!("⚠️ Skipping Diesel join_request tests: {}", e);
                return None;
            }
        };

        let mut conn = match pool.get() {
            Ok(conn) => conn,
            Err(e) => {
                println!("⚠️ Skipping Diesel join_request tests (get conn): {:?}", e);
                return None;
            }
        };
        // S4-C02: IM rows need their app bound to a tenant (ab_im.derive_tenant_id); register the default app.
        bind_default_app(&mut conn);

        if let Err(e) = diesel::sql_query(
            "CREATE TABLE IF NOT EXISTS channel_join_requests (\
                app_id BIGINT NOT NULL DEFAULT 0,\
                channel_id BIGINT NOT NULL,\
                user_id BIGINT NOT NULL,\
                requested_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                PRIMARY KEY (app_id, channel_id, user_id)\
            )",
        )
        .execute(&mut conn)
        {
            println!(
                "⚠️ Skipping Diesel join_request tests (prepare table): {:?}",
                e
            );
            return None;
        }
        let repair_statements = [
            "ALTER TABLE channel_join_requests ADD COLUMN IF NOT EXISTS app_id BIGINT NOT NULL DEFAULT 0",
            "DO $$ DECLARE pk_name text; BEGIN \
                SELECT conname INTO pk_name FROM pg_constraint \
                WHERE conrelid = 'channel_join_requests'::regclass AND contype = 'p'; \
                IF pk_name IS NOT NULL THEN \
                    BEGIN \
                        EXECUTE format('ALTER TABLE channel_join_requests DROP CONSTRAINT %I', pk_name); \
                    EXCEPTION WHEN undefined_object THEN \
                        NULL; \
                    END; \
                END IF; \
            END $$",
            "DO $$ BEGIN \
                IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'channel_join_requests'::regclass AND contype = 'p') THEN \
                    BEGIN \
                        ALTER TABLE channel_join_requests ADD PRIMARY KEY (app_id, channel_id, user_id); \
                    EXCEPTION WHEN duplicate_table OR invalid_table_definition THEN \
                        NULL; \
                    END; \
                END IF; \
            END $$",
        ];
        for statement in repair_statements {
            if let Err(e) = diesel::sql_query(statement).execute(&mut conn) {
                println!(
                    "⚠️ Skipping Diesel join_request tests (repair table): {:?}",
                    e
                );
                return None;
            }
        }

        Some((DieselJoinRequestRepository::new(pool.clone()), pool))
    }

    #[cfg(feature = "im")]
    fn cleanup_channel(pool: &mp_server::db::DbPool, channel_id: i64) {
        use mp_server::schema::channel_join_requests;

        if let Ok(mut conn) = pool.get() {
            let _ = diesel::delete(
                channel_join_requests::table
                    .filter(channel_join_requests::channel_id.eq(channel_id)),
            )
            .execute(&mut conn);
        }
    }

    #[cfg(feature = "im")]
    fn unique_channel_id(suffix: i64) -> i64 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let bounded = (nanos % 9_000_000_000_000_000_000u128) as i64;
        bounded.saturating_add(suffix)
    }

    #[cfg(feature = "im")]
    fn try_get_matchmaking_repo() -> Option<(DieselMatchmakingRepository, mp_server::db::DbPool)> {
        if env::var("DATABASE_URL").is_err() {
            env::set_var(
                "DATABASE_URL",
                "postgres://uakweb:uakweb123@127.0.0.1:5432/uakweb",
            );
        }

        let pool = match mp_server::db::establish_connection_pool() {
            Ok(pool) => pool,
            Err(e) => {
                println!("⚠️ Skipping Diesel matchmaking tests: {}", e);
                return None;
            }
        };

        let mut conn = match pool.get() {
            Ok(conn) => conn,
            Err(e) => {
                println!("⚠️ Skipping Diesel matchmaking tests (get conn): {:?}", e);
                return None;
            }
        };

        if let Err(e) = diesel::sql_query(
            "CREATE TABLE IF NOT EXISTS public.matchmaking (\
                id BIGSERIAL PRIMARY KEY,\
                title VARCHAR(255) NOT NULL,\
                game VARCHAR(100) NOT NULL,\
                mode VARCHAR(100),\
                rank VARCHAR(100),\
                start_time TIMESTAMPTZ,\
                total_seats INTEGER NOT NULL CHECK (total_seats >= 1),\
                filled_seats INTEGER NOT NULL DEFAULT 1 CHECK (filled_seats >= 0),\
                chat_id BIGINT NOT NULL,\
                message_id BIGINT NOT NULL,\
                status VARCHAR(32) NOT NULL DEFAULT 'waiting',\
                creator_id BIGINT NOT NULL,\
                template_id BIGINT,\
                metadata JSONB,\
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                UNIQUE (chat_id, message_id)\
            )",
        )
        .execute(&mut conn)
        {
            println!(
                "⚠️ Skipping Diesel matchmaking tests (prepare table): {:?}",
                e
            );
            return None;
        }

        Some((DieselMatchmakingRepository::new(pool.clone()), pool))
    }

    #[cfg(feature = "im")]
    fn cleanup_matchmaking_chat(pool: &mp_server::db::DbPool, chat_id: i64) {
        use mp_server::schema::matchmaking;

        if let Ok(mut conn) = pool.get() {
            let _ = diesel::delete(matchmaking::table.filter(matchmaking::chat_id.eq(chat_id)))
                .execute(&mut conn);
        }
    }

    #[cfg(feature = "im")]
    fn try_get_chat_channel_repos() -> Option<ChatChannelRepoBundle> {
        if env::var("DATABASE_URL").is_err() {
            env::set_var(
                "DATABASE_URL",
                "postgres://uakweb:uakweb123@127.0.0.1:5432/uakweb",
            );
        }

        let pool = match mp_server::db::establish_connection_pool() {
            Ok(pool) => pool,
            Err(e) => {
                println!("⚠️ Skipping Diesel chat/channel tests: {}", e);
                return None;
            }
        };

        let mut conn = match pool.get() {
            Ok(conn) => conn,
            Err(e) => {
                println!("⚠️ Skipping Diesel chat/channel tests (get conn): {:?}", e);
                return None;
            }
        };
        // S4-C02: IM rows need their app bound to a tenant (ab_im.derive_tenant_id); register the default app.
        bind_default_app(&mut conn);

        let statements = [
            "CREATE TABLE IF NOT EXISTS chats (\
                id BIGSERIAL PRIMARY KEY,\
                title VARCHAR(255) NOT NULL,\
                chat_type VARCHAR(32) NOT NULL DEFAULT 'private',\
                photo_id VARCHAR(255),\
                about TEXT,\
                creator_id BIGINT NOT NULL,\
                participant_count INTEGER NOT NULL DEFAULT 0,\
                max_participants INTEGER NOT NULL DEFAULT 200,\
                admin_rights_default BIGINT NOT NULL DEFAULT 0,\
                banned_rights_default BIGINT NOT NULL DEFAULT 0,\
                pts BIGINT NOT NULL DEFAULT 0,\
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                deleted_at TIMESTAMPTZ\
            )",
            "CREATE TABLE IF NOT EXISTS chat_participants (\
                chat_id BIGINT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,\
                user_id BIGINT NOT NULL,\
                role VARCHAR(32) NOT NULL DEFAULT 'member',\
                admin_rights BIGINT NOT NULL DEFAULT 0,\
                banned_rights BIGINT NOT NULL DEFAULT 0,\
                inviter_id BIGINT,\
                joined_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                PRIMARY KEY (chat_id, user_id)\
            )",
            "CREATE TABLE IF NOT EXISTS channels (\
                id BIGSERIAL PRIMARY KEY,\
                title VARCHAR(255) NOT NULL,\
                channel_type VARCHAR(32) NOT NULL,\
                username VARCHAR(64),\
                photo_id VARCHAR(255),\
                about TEXT,\
                creator_id BIGINT NOT NULL,\
                participant_count INTEGER NOT NULL DEFAULT 0,\
                pts BIGINT NOT NULL DEFAULT 0,\
                slowmode_seconds INTEGER NOT NULL DEFAULT 0,\
                forum_enabled BOOLEAN NOT NULL DEFAULT FALSE,\
                antispam_enabled BOOLEAN NOT NULL DEFAULT FALSE,\
                join_request_required BOOLEAN NOT NULL DEFAULT FALSE,\
                invite_link VARCHAR(255),\
                admin_rights_default BIGINT NOT NULL DEFAULT 0,\
                banned_rights_default BIGINT NOT NULL DEFAULT 0,\
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                deleted_at TIMESTAMPTZ\
            )",
            "CREATE TABLE IF NOT EXISTS channel_participants (\
                channel_id BIGINT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,\
                user_id BIGINT NOT NULL,\
                role VARCHAR(32) NOT NULL DEFAULT 'subscriber',\
                admin_rights BIGINT NOT NULL DEFAULT 0,\
                banned_rights BIGINT NOT NULL DEFAULT 0,\
                inviter_id BIGINT,\
                joined_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                banned_until TIMESTAMPTZ,\
                PRIMARY KEY (channel_id, user_id)\
            )",
            "CREATE TABLE IF NOT EXISTS forum_topics (\
                id BIGSERIAL PRIMARY KEY,\
                channel_id BIGINT NOT NULL REFERENCES channels(id) ON DELETE CASCADE,\
                title VARCHAR(255) NOT NULL,\
                icon_color INTEGER,\
                icon_emoji_id BIGINT,\
                creator_id BIGINT NOT NULL,\
                pinned BOOLEAN NOT NULL DEFAULT FALSE,\
                closed BOOLEAN NOT NULL DEFAULT FALSE,\
                message_count BIGINT NOT NULL DEFAULT 0,\
                last_message_id BIGINT,\
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()\
            )",
        ];

        for statement in statements {
            if let Err(e) = diesel::sql_query(statement).execute(&mut conn) {
                println!(
                    "⚠️ Skipping Diesel chat/channel tests (prepare table): {:?}",
                    e
                );
                return None;
            }
        }

        Some((
            DieselChatRepository::new(pool.clone()),
            DieselChatParticipantRepository::new(pool.clone()),
            DieselChannelRepository::new(pool.clone()),
            DieselChannelParticipantRepository::new(pool.clone()),
            DieselForumTopicRepository::new(pool.clone()),
            pool,
        ))
    }

    #[cfg(feature = "im")]
    fn try_get_contact_repo() -> Option<(DieselContactRepository, mp_server::db::DbPool)> {
        if env::var("DATABASE_URL").is_err() {
            env::set_var(
                "DATABASE_URL",
                "postgres://uakweb:uakweb123@127.0.0.1:5432/uakweb",
            );
        }

        let pool = match mp_server::db::establish_connection_pool() {
            Ok(pool) => pool,
            Err(e) => {
                println!("⚠️ Skipping Diesel contact tests: {}", e);
                return None;
            }
        };

        let mut conn = match pool.get() {
            Ok(conn) => conn,
            Err(e) => {
                println!("⚠️ Skipping Diesel contact tests (get conn): {:?}", e);
                return None;
            }
        };
        // S4-C02: IM rows need their app bound to a tenant (ab_im.derive_tenant_id); register the default app.
        bind_default_app(&mut conn);

        let statements = [
            "CREATE TABLE IF NOT EXISTS user_contacts (\
                app_id BIGINT NOT NULL DEFAULT 0,\
                owner_user_id BIGINT NOT NULL,\
                contact_user_id BIGINT NOT NULL,\
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                PRIMARY KEY (app_id, owner_user_id, contact_user_id)\
            )",
            "CREATE TABLE IF NOT EXISTS user_blocked_users (\
                app_id BIGINT NOT NULL DEFAULT 0,\
                owner_user_id BIGINT NOT NULL,\
                blocked_user_id BIGINT NOT NULL,\
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                PRIMARY KEY (app_id, owner_user_id, blocked_user_id)\
            )",
            "CREATE TABLE IF NOT EXISTS user_privacy_rules (\
                app_id BIGINT NOT NULL DEFAULT 0,\
                owner_user_id BIGINT NOT NULL,\
                privacy_key VARCHAR(64) NOT NULL,\
                rule_order INT NOT NULL,\
                rule_variant VARCHAR(64) NOT NULL,\
                user_ids_json TEXT,\
                chat_ids_json TEXT,\
                created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
                PRIMARY KEY (app_id, owner_user_id, privacy_key, rule_order)\
            )",
        ];

        for statement in statements {
            if let Err(e) = diesel::sql_query(statement).execute(&mut conn) {
                println!("⚠️ Skipping Diesel contact tests (prepare table): {:?}", e);
                return None;
            }
        }
        let repair_statements = [
            "ALTER TABLE user_contacts ADD COLUMN IF NOT EXISTS app_id BIGINT NOT NULL DEFAULT 0",
            "DO $$ DECLARE pk_name text; BEGIN \
                SELECT conname INTO pk_name FROM pg_constraint \
                WHERE conrelid = 'user_contacts'::regclass AND contype = 'p'; \
                IF pk_name IS NOT NULL THEN \
                    BEGIN \
                        EXECUTE format('ALTER TABLE user_contacts DROP CONSTRAINT %I', pk_name); \
                    EXCEPTION WHEN undefined_object THEN \
                        NULL; \
                    END; \
                END IF; \
            END $$",
            "DO $$ BEGIN \
                IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'user_contacts'::regclass AND contype = 'p') THEN \
                    BEGIN \
                        ALTER TABLE user_contacts ADD PRIMARY KEY (app_id, owner_user_id, contact_user_id); \
                    EXCEPTION WHEN duplicate_table OR invalid_table_definition THEN \
                        NULL; \
                    END; \
                END IF; \
            END $$",
            "ALTER TABLE user_blocked_users ADD COLUMN IF NOT EXISTS app_id BIGINT NOT NULL DEFAULT 0",
            "DO $$ DECLARE pk_name text; BEGIN \
                SELECT conname INTO pk_name FROM pg_constraint \
                WHERE conrelid = 'user_blocked_users'::regclass AND contype = 'p'; \
                IF pk_name IS NOT NULL THEN \
                    BEGIN \
                        EXECUTE format('ALTER TABLE user_blocked_users DROP CONSTRAINT %I', pk_name); \
                    EXCEPTION WHEN undefined_object THEN \
                        NULL; \
                    END; \
                END IF; \
            END $$",
            "DO $$ BEGIN \
                IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'user_blocked_users'::regclass AND contype = 'p') THEN \
                    BEGIN \
                        ALTER TABLE user_blocked_users ADD PRIMARY KEY (app_id, owner_user_id, blocked_user_id); \
                    EXCEPTION WHEN duplicate_table OR invalid_table_definition THEN \
                        NULL; \
                    END; \
                END IF; \
            END $$",
            "ALTER TABLE user_privacy_rules ADD COLUMN IF NOT EXISTS app_id BIGINT NOT NULL DEFAULT 0",
            "DO $$ DECLARE pk_name text; BEGIN \
                SELECT conname INTO pk_name FROM pg_constraint \
                WHERE conrelid = 'user_privacy_rules'::regclass AND contype = 'p'; \
                IF pk_name IS NOT NULL THEN \
                    BEGIN \
                        EXECUTE format('ALTER TABLE user_privacy_rules DROP CONSTRAINT %I', pk_name); \
                    EXCEPTION WHEN undefined_object THEN \
                        NULL; \
                    END; \
                END IF; \
            END $$",
            "DO $$ BEGIN \
                IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'user_privacy_rules'::regclass AND contype = 'p') THEN \
                    BEGIN \
                        ALTER TABLE user_privacy_rules ADD PRIMARY KEY (app_id, owner_user_id, privacy_key, rule_order); \
                    EXCEPTION WHEN duplicate_table OR invalid_table_definition THEN \
                        NULL; \
                    END; \
                END IF; \
            END $$",
        ];
        for statement in repair_statements {
            if let Err(e) = diesel::sql_query(statement).execute(&mut conn) {
                println!("⚠️ Skipping Diesel contact tests (repair table): {:?}", e);
                return None;
            }
        }

        Some((DieselContactRepository::new(pool.clone()), pool))
    }

    #[cfg(feature = "im")]
    fn cleanup_contact_scope(pool: &mp_server::db::DbPool, owner_user_id: i64) {
        use mp_server::schema::{user_blocked_users, user_contacts, user_privacy_rules};

        if let Ok(mut conn) = pool.get() {
            let _ = diesel::delete(
                user_contacts::table.filter(user_contacts::owner_user_id.eq(owner_user_id)),
            )
            .execute(&mut conn);
            let _ = diesel::delete(
                user_blocked_users::table
                    .filter(user_blocked_users::owner_user_id.eq(owner_user_id)),
            )
            .execute(&mut conn);
            let _ = diesel::delete(
                user_privacy_rules::table
                    .filter(user_privacy_rules::owner_user_id.eq(owner_user_id)),
            )
            .execute(&mut conn);
        }
    }

    #[cfg(feature = "im")]
    fn cleanup_chat_channel_scope(pool: &mp_server::db::DbPool, creator_id: i64) {
        use mp_server::schema::{channels, chats};

        if let Ok(mut conn) = pool.get() {
            let _ = diesel::delete(channels::table.filter(channels::creator_id.eq(creator_id)))
                .execute(&mut conn);
            let _ = diesel::delete(chats::table.filter(chats::creator_id.eq(creator_id)))
                .execute(&mut conn);
        }
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_diesel_join_request_repository_roundtrip() {
        let (repo, pool) = match try_get_join_request_repo() {
            Some(v) => v,
            None => return,
        };

        let channel_id = unique_channel_id(1);
        let user_id = 4101;
        cleanup_channel(&pool, channel_id);

        assert!(repo.add(channel_id, user_id).await.unwrap());
        assert!(!repo.add(channel_id, user_id).await.unwrap());
        assert!(repo.exists(channel_id, user_id).await.unwrap());

        let users = repo.take_all(channel_id).await.unwrap();
        assert_eq!(users, vec![user_id]);
        assert!(!repo.exists(channel_id, user_id).await.unwrap());

        cleanup_channel(&pool, channel_id);
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_diesel_join_request_repository_concurrent_add_idempotent() {
        let (repo, pool) = match try_get_join_request_repo() {
            Some(v) => v,
            None => return,
        };

        let channel_id = unique_channel_id(2);
        let user_id = 4102;
        cleanup_channel(&pool, channel_id);

        let repo = std::sync::Arc::new(repo);
        let mut handles = Vec::new();
        for _ in 0..16 {
            let repo_cloned = repo.clone();
            handles.push(tokio::spawn(async move {
                repo_cloned.add(channel_id, user_id).await.unwrap_or(false)
            }));
        }

        let mut inserted_count = 0;
        for h in handles {
            if h.await.unwrap_or(false) {
                inserted_count += 1;
            }
        }

        assert_eq!(inserted_count, 1);
        assert!(repo.exists(channel_id, user_id).await.unwrap());

        cleanup_channel(&pool, channel_id);
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_diesel_matchmaking_repository_roundtrip() {
        let (repo, pool) = match try_get_matchmaking_repo() {
            Some(v) => v,
            None => return,
        };

        let chat_id = unique_channel_id(31);
        cleanup_matchmaking_chat(&pool, chat_id);

        let created = repo
            .create(NewMatchmakingEntity {
                title: "db-roundtrip".to_string(),
                game: "lol".to_string(),
                mode: Some("ranked".to_string()),
                rank: None,
                start_time: Some(chrono::Utc::now()),
                total_seats: 5,
                chat_id,
                message_id: 88001,
                creator_id: 501,
                template_id: None,
                metadata: Some(serde_json::json!({"source": "db-test"})),
            })
            .await
            .unwrap();

        assert_eq!(created.status, MatchmakingStatus::Waiting);
        assert_eq!(created.filled_seats, 1);

        let by_id = repo.find_by_id(created.id).await.unwrap().unwrap();
        assert_eq!(by_id.chat_id, chat_id);

        let updated = repo
            .update(
                created.id,
                UpdateMatchmakingEntity {
                    status: Some(MatchmakingStatus::InProgress),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(updated.status, MatchmakingStatus::InProgress);

        cleanup_matchmaking_chat(&pool, chat_id);
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_diesel_matchmaking_repository_search_and_bounds() {
        let (repo, pool) = match try_get_matchmaking_repo() {
            Some(v) => v,
            None => return,
        };

        let chat_id = unique_channel_id(32);
        cleanup_matchmaking_chat(&pool, chat_id);

        let first = repo
            .create(NewMatchmakingEntity {
                title: "db-search-a".to_string(),
                game: "lol".to_string(),
                mode: Some("ranked".to_string()),
                rank: None,
                start_time: None,
                total_seats: 2,
                chat_id,
                message_id: 88002,
                creator_id: 502,
                template_id: None,
                metadata: None,
            })
            .await
            .unwrap();

        let second = repo
            .create(NewMatchmakingEntity {
                title: "db-search-b".to_string(),
                game: "valorant".to_string(),
                mode: None,
                rank: None,
                start_time: None,
                total_seats: 3,
                chat_id,
                message_id: 88003,
                creator_id: 502,
                template_id: None,
                metadata: None,
            })
            .await
            .unwrap();

        let filled = repo.increment_seats(first.id).await.unwrap();
        assert_eq!(filled, 2);
        let full_err = repo.increment_seats(first.id).await.unwrap_err();
        assert!(matches!(
            full_err,
            mp_server::repository::RepositoryError::Validation(_)
        ));

        repo.update(
            second.id,
            UpdateMatchmakingEntity {
                status: Some(MatchmakingStatus::Finished),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        let search = repo
            .search(
                MatchmakingFilter {
                    game: Some("lol".to_string()),
                    status: Some(MatchmakingStatus::Waiting),
                    creator_id: Some(502),
                    has_open_seats: Some(false),
                    ..Default::default()
                },
                Pagination {
                    page: 1,
                    page_size: 20,
                },
            )
            .await
            .unwrap();

        assert_eq!(search.total, 1);
        assert_eq!(search.items[0].id, first.id);

        cleanup_matchmaking_chat(&pool, chat_id);
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_diesel_chat_channel_forum_repositories_roundtrip() {
        let (
            chat_repo,
            chat_participant_repo,
            channel_repo,
            channel_participant_repo,
            forum_topic_repo,
            pool,
        ) = match try_get_chat_channel_repos() {
            Some(v) => v,
            None => return,
        };

        let creator_id = unique_channel_id(50);
        let chat_user_id = creator_id.saturating_add(1);
        let channel_user_id = creator_id.saturating_add(2);
        cleanup_chat_channel_scope(&pool, creator_id);

        let chat = chat_repo
            .create(NewChatEntity {
                title: format!("diesel-chat-{}", creator_id),
                chat_type: ChatType::Private,
                creator_id,
                max_participants: 200,
                about: Some("db chat test".to_string()),
            })
            .await
            .unwrap();

        assert_eq!(chat.chat_type, ChatType::Private);

        chat_participant_repo
            .add(NewChatParticipantEntity {
                chat_id: chat.id,
                user_id: chat_user_id,
                role: ParticipantRole::Member,
                inviter_id: Some(creator_id),
            })
            .await
            .unwrap();

        assert!(chat_participant_repo
            .is_member(chat.id, chat_user_id)
            .await
            .unwrap());
        assert_eq!(chat_repo.list_by_user(chat_user_id).await.unwrap().len(), 1);

        let channel_username = format!("dbch{}", creator_id.abs());
        let channel = channel_repo
            .create(NewChannelEntity {
                title: format!("diesel-channel-{}", creator_id),
                channel_type: ChannelType::Megagroup,
                creator_id,
                username: Some(channel_username.clone()),
                about: Some("db channel test".to_string()),
            })
            .await
            .unwrap();

        assert!(channel_repo
            .username_exists(&channel_username)
            .await
            .unwrap());

        channel_participant_repo
            .add(NewChannelParticipantEntity {
                channel_id: channel.id,
                user_id: channel_user_id,
                role: ChannelParticipantRole::Subscriber,
                inviter_id: Some(creator_id),
            })
            .await
            .unwrap();

        assert!(channel_participant_repo
            .is_member(channel.id, channel_user_id)
            .await
            .unwrap());

        let search = channel_repo
            .search(
                "diesel-channel",
                ChannelFilter {
                    creator_id: Some(creator_id),
                    ..Default::default()
                },
                Pagination {
                    page: 1,
                    page_size: 20,
                },
            )
            .await
            .unwrap();

        assert_eq!(search.total, 1);
        assert_eq!(search.items[0].id, channel.id);

        let topic = forum_topic_repo
            .create(NewForumTopicEntity {
                channel_id: channel.id,
                title: "db-topic".to_string(),
                creator_id,
                icon_color: Some(0x00ff00),
                icon_emoji_id: None,
            })
            .await
            .unwrap();

        let topics = forum_topic_repo
            .list_by_channel(
                channel.id,
                Pagination {
                    page: 1,
                    page_size: 20,
                },
            )
            .await
            .unwrap();
        assert_eq!(topics.total, 1);
        assert_eq!(topics.items[0].id, topic.id);

        forum_topic_repo.delete(topic.id).await.unwrap();
        assert_eq!(forum_topic_repo.count(channel.id).await.unwrap(), 0);

        cleanup_chat_channel_scope(&pool, creator_id);
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_diesel_contact_privacy_block_roundtrip() {
        let (repo, pool) = match try_get_contact_repo() {
            Some(v) => v,
            None => return,
        };

        let owner_user_id = unique_channel_id(71);
        let contact_a = owner_user_id.saturating_add(1);
        let contact_b = owner_user_id.saturating_add(2);
        cleanup_contact_scope(&pool, owner_user_id);

        let contacts = repo
            .add_contacts(owner_user_id, vec![contact_b, contact_a, contact_b])
            .await
            .unwrap();
        assert_eq!(contacts, vec![contact_a, contact_b]);
        assert!(repo.has_contact(owner_user_id, contact_a).await.unwrap());

        let blocked = repo
            .block_users(owner_user_id, vec![contact_b])
            .await
            .unwrap();
        assert_eq!(blocked, vec![contact_b]);
        assert!(repo.is_blocked(owner_user_id, contact_b).await.unwrap());
        assert_eq!(
            repo.get_blocked_users(owner_user_id).await.unwrap(),
            vec![contact_b]
        );

        let rules = vec![
            PrivacyRuleEntity {
                variant: "allow_all".to_string(),
                user_ids: vec![],
                chat_ids: vec![],
            },
            PrivacyRuleEntity {
                variant: "disallow_users".to_string(),
                user_ids: vec![contact_b],
                chat_ids: vec![],
            },
        ];
        repo.set_privacy_rules(owner_user_id, "status_timestamp".to_string(), rules.clone())
            .await
            .unwrap();
        let persisted = repo
            .get_privacy_rules(owner_user_id, "status_timestamp")
            .await
            .unwrap();
        assert_eq!(persisted, rules);

        repo.unblock_users(owner_user_id, vec![contact_b])
            .await
            .unwrap();
        assert!(!repo.is_blocked(owner_user_id, contact_b).await.unwrap());

        cleanup_contact_scope(&pool, owner_user_id);
    }
}

// ========================================
// ScyllaDB 测试
// ========================================

// ========================================
// MongoDB 测试
// ========================================

// ========================================
// FoundationDB 测试
// ========================================

// ========================================
// DuckDB 测试
// ========================================

// ========================================
// ClickHouse 测试
// ========================================

// ========================================
// Analytics SQL contract tests: removed in migration S2 with the DuckDB/ClickHouse backends (Q5).
// ========================================

// ========================================
// 综合测试报告
// ========================================
#[test]
fn test_connection_report() {
    println!("\n");
    println!("╔════════════════════════════════════════════════════════════╗");
    println!("║            Database Connection Test Report                  ║");
    println!("╠════════════════════════════════════════════════════════════╣");

    #[cfg(feature = "diesel-backend")]
    println!("║ ✓ diesel-backend (PostgreSQL)  - ENABLED                   ║");
    #[cfg(not(feature = "diesel-backend"))]
    println!("║ ○ diesel-backend (PostgreSQL)  - disabled                  ║");

    println!("║ ○ scylla-backend (ScyllaDB)    - disabled                  ║");

    println!("║ ○ mongo-backend (MongoDB)      - disabled                  ║");

    println!("║ ○ analytics-duckdb (DuckDB)    - disabled                  ║");

    println!("║ ○ analytics-clickhouse (CH)    - disabled                  ║");

    println!("║ ○ foundationdb-backend (FDB)   - disabled (needs local)    ║");

    println!("╚════════════════════════════════════════════════════════════╝");
    println!("\n");
}
