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
#[cfg(all(feature = "diesel-backend", feature = "im"))]
#[path = "support/pg_test_db.rs"]
mod pg_test_db;

#[cfg(feature = "diesel-backend")]
mod diesel_tests {
    #[cfg(feature = "im")]
    use diesel::prelude::*;
    #[cfg(feature = "im")]
    use mp_server::repository::chat_channel_entities::{
        ChannelParticipantRole, ChannelType, ChatType, NewChannelEntity,
        NewChannelParticipantEntity, NewChatEntity, NewChatParticipantEntity, ParticipantRole,
        PrivacyRuleEntity,
    };
    #[cfg(feature = "im")]
    use mp_server::repository::chat_channel_traits::ChannelFilter;
    #[cfg(feature = "im")]
    use mp_server::repository::diesel_impl::{
        DieselChannelParticipantRepository, DieselChannelRepository,
        DieselChatParticipantRepository, DieselChatRepository, DieselContactRepository,
    };
    #[cfg(feature = "im")]
    use mp_server::repository::traits::Pagination;
    #[cfg(feature = "im")]
    use mp_server::repository::{
        ChannelParticipantRepository, ChannelRepository, ChatParticipantRepository, ChatRepository,
        ContactRepository,
    };
    use std::env;

    #[test]
    fn test_diesel_postgres_connection() {
        use mp_server::db::establish_connection_pool;

        // The runtime pool reads DATABASE_URL. It must come from the throwaway test environment: the test no longer
        // falls back to a developer database on 127.0.0.1:5432 and no longer skips when the pool cannot be built.
        assert!(
            env::var("DATABASE_URL").is_ok(),
            "DATABASE_URL must point at a throwaway PostgreSQL; run under `scripts/migrate/test-env.sh run -- ...`"
        );
        let pool = establish_connection_pool().expect("create PostgreSQL (Diesel) pool");
        pool.get()
            .expect("PostgreSQL (Diesel) connection should succeed");
        assert_eq!(pool.max_size(), 10);
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_chat_and_channel_membership_preserves_retired_social_rows() {
        let pool = super::pg_test_db::fresh_pool("chat_channel_membership", 4);
        let chat_repo = DieselChatRepository::new(pool.clone());
        let chat_participant_repo = DieselChatParticipantRepository::new(pool.clone());
        let channel_repo = DieselChannelRepository::new(pool.clone());
        let channel_participant_repo = DieselChannelParticipantRepository::new(pool.clone());
        let creator_id = 50;
        let chat_user_id = 51;
        let channel_user_id = 52;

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

        let app_id = mp_server::config::get_default_app_id();
        {
            let mut conn = pool.get().expect("connection for legacy rows");
            diesel::sql_query(
                "INSERT INTO ab_im.channel_join_requests (app_id, channel_id, user_id) \
                 VALUES ($1, $2, $3)",
            )
            .bind::<diesel::sql_types::BigInt, _>(app_id)
            .bind::<diesel::sql_types::BigInt, _>(channel.id)
            .bind::<diesel::sql_types::BigInt, _>(channel_user_id)
            .execute(&mut conn)
            .expect("seed historical join request");
            diesel::sql_query(
                "INSERT INTO ab_im.forum_topics (app_id, channel_id, title, creator_id) \
                 VALUES ($1, $2, 'old topic', $3)",
            )
            .bind::<diesel::sql_types::BigInt, _>(app_id)
            .bind::<diesel::sql_types::BigInt, _>(channel.id)
            .bind::<diesel::sql_types::BigInt, _>(creator_id)
            .execute(&mut conn)
            .expect("seed historical forum topic");
        }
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

        #[derive(QueryableByName)]
        struct RetainedRows {
            #[diesel(sql_type = diesel::sql_types::Bool)]
            join_request: bool,
            #[diesel(sql_type = diesel::sql_types::Bool)]
            forum_topic: bool,
        }

        let retained = diesel::sql_query(
            "SELECT EXISTS (SELECT 1 FROM ab_im.channel_join_requests \
             WHERE app_id = $1 AND channel_id = $2 AND user_id = $3) AS join_request, \
             EXISTS (SELECT 1 FROM ab_im.forum_topics \
             WHERE app_id = $1 AND channel_id = $2 AND title = 'old topic') AS forum_topic",
        )
        .bind::<diesel::sql_types::BigInt, _>(app_id)
        .bind::<diesel::sql_types::BigInt, _>(channel.id)
        .bind::<diesel::sql_types::BigInt, _>(channel_user_id)
        .get_result::<RetainedRows>(&mut pool.get().expect("connection to inspect legacy rows"))
        .expect("read historical rows after membership write");
        assert!(retained.join_request);
        assert!(retained.forum_topic);
    }

    #[cfg(feature = "im")]
    #[tokio::test]
    async fn test_diesel_contact_privacy_block_roundtrip() {
        let pool = super::pg_test_db::fresh_pool("contact_privacy", 4);
        let repo = DieselContactRepository::new(pool);
        let owner_user_id = 71;
        let contact_a = 72;
        let contact_b = 73;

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
