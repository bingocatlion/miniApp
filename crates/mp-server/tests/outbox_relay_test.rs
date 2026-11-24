#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::sql_types::BigInt;
use diesel::QueryableByName;
use diesel::{sql_query, RunQueryDsl};
use mp_server::db::DbConnection;
use mp_server::outbox::relay::{
    OutboxRecord, OutboxRelayWorker, OutboxSink, OutboxSource, PostgresOutboxSource,
};
use mp_server::outbox::{NewSearchOutbox, OutboxWriter, PostgresOutboxWriter};
use mp_server::repository::diesel_impl::TenantTx;
use mp_server::worker::{Worker, WorkerCtx};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

/// Search and analytics outboxes persist retry state so a worker restart keeps backoff intact.
#[test]
fn should_persist_retry_schedule_for_search_and_analytics() {
    // given
    let database_url = pg_test_db::fresh_database_url("outbox_retry_schema");
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<DbConnection>::new(database_url))
        .expect("build PostgreSQL contract pool");
    let mut connection = pool.get().expect("get PostgreSQL connection");

    // when
    let count = sql_query(
        "SELECT COUNT(*) AS count FROM information_schema.columns WHERE (table_schema = 'mp_search' AND table_name = 'search_outbox' AND column_name = 'next_attempt_at') OR (table_schema = 'mp_analytics' AND table_name = 'analytics_outbox' AND column_name IN ('attempts', 'next_attempt_at'))",
    )
    .get_result::<CountRow>(&mut connection)
    .expect("query outbox retry columns")
    .count;

    // then
    assert_eq!(count, 3, "all durable retry columns must exist");
}

/// Each platform outbox source maps its table fields into the common relay record.
#[test]
fn outbox_sources_map_all_four_tables() {
    // given
    let database_url = pg_test_db::fresh_database_url("outbox_source_mapping");
    let pool = Pool::builder()
        .max_size(1)
        .build(ConnectionManager::<DbConnection>::new(database_url))
        .expect("build PostgreSQL contract pool");
    let tenant_id = Uuid::new_v4();
    let mut connection = pool.get().expect("get PostgreSQL connection");
    sql_query("INSERT INTO mp_search.search_outbox (tenant_id, index, doc_id, op, generation, payload) VALUES ($1, 'miniapp', 'source-search', 'upsert', 1, '{}')")
        .bind::<diesel::sql_types::Uuid, _>(tenant_id)
        .execute(&mut connection)
        .expect("insert search outbox row");
    sql_query("INSERT INTO mp_analytics.analytics_outbox (tenant_id, event, ts, payload) VALUES ($1, 'source.analytics', now(), '{}')")
        .bind::<diesel::sql_types::Uuid, _>(tenant_id)
        .execute(&mut connection)
        .expect("insert analytics outbox row");
    sql_query("INSERT INTO mp_notify.webhook_delivery (tenant_id, client_id, event, event_id, payload) VALUES ($1, 'source-client', 'source.webhook', $2, '{}')")
        .bind::<diesel::sql_types::Uuid, _>(tenant_id)
        .bind::<diesel::sql_types::Uuid, _>(Uuid::new_v4())
        .execute(&mut connection)
        .expect("insert webhook row");
    sql_query("INSERT INTO mp_notify.mail_queue (tenant_id, to_addr, template, locale, params) VALUES ($1, 'test@example.invalid', 'source-mail', 'en-US', '{}')")
        .bind::<diesel::sql_types::Uuid, _>(tenant_id)
        .execute(&mut connection)
        .expect("insert mail row");

    let now = Utc::now() + chrono::Duration::seconds(1);
    let sources = [
        (PostgresOutboxSource::search(), "search", "upsert"),
        (
            PostgresOutboxSource::analytics(),
            "analytics",
            "source.analytics",
        ),
        (PostgresOutboxSource::webhook(), "notify", "source.webhook"),
        (PostgresOutboxSource::mail(), "mail", "source-mail"),
    ];

    // when / then
    for (source, expected_domain, expected_kind) in sources {
        let records = source
            .fetch_due(&mut connection, now, 10)
            .expect("fetch source records");
        assert_eq!(records.len(), 1, "source {expected_domain}");
        assert_eq!(records[0].domain, expected_domain);
        assert_eq!(records[0].kind, expected_kind);
        assert_eq!(records[0].tenant_id, Some(tenant_id));
        assert_eq!(
            source
                .pending_count(&mut connection)
                .expect("count pending"),
            1
        );
        source
            .schedule_retry(
                &mut connection,
                &records[0],
                now + chrono::Duration::seconds(1),
            )
            .expect("persist source retry");
        assert!(source
            .fetch_due(&mut connection, now, 10)
            .expect("skip not-yet-due source row")
            .is_empty());
        let due_again = source
            .fetch_due(&mut connection, now + chrono::Duration::seconds(1), 10)
            .expect("fetch due retry");
        assert_eq!(due_again.len(), 1);
        assert_eq!(due_again[0].attempts, 1);
        source
            .mark_delivered(&mut connection, &due_again[0], now)
            .expect("mark source row delivered");
        assert_eq!(
            source
                .pending_count(&mut connection)
                .expect("count completed"),
            0
        );
    }
}

struct FailOnceSink {
    calls: AtomicUsize,
}

#[async_trait]
impl OutboxSink for FailOnceSink {
    async fn deliver(&self, _record: OutboxRecord) -> Result<(), String> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if call == 0 {
            Err("temporary sink failure".to_owned())
        } else {
            Ok(())
        }
    }
}

/// Failed delivery persists backoff, then a later tick acknowledges the row and clears its gauge.
#[tokio::test]
async fn outbox_relay_retries_failed_delivery_and_marks_success() {
    // given
    let database_url = pg_test_db::fresh_database_url("outbox_relay_retry");
    let pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::<DbConnection>::new(database_url))
        .expect("build PostgreSQL contract pool");
    let tenant_id = Uuid::new_v4();
    let doc_id = format!("relay-{}", Uuid::new_v4());
    let mut connection = pool.get().expect("get PostgreSQL connection");
    TenantTx::run_outbox(&mut connection, tenant_id, |tx| {
        PostgresOutboxWriter.write_search(
            tx,
            NewSearchOutbox {
                index: "miniapp".to_owned(),
                doc_id: doc_id.clone(),
                op: "upsert".to_owned(),
                generation: 1,
                payload: None,
            },
        )
    })
    .expect("write search outbox row");
    sql_query("INSERT INTO mp_platform.worker_lease (name, holder, expires_at, fencing) VALUES ('outbox_relay_search', 'relay-test', now() + interval '5 minutes', 1)")
        .execute(&mut connection)
        .expect("seed relay worker lease");

    let now = Arc::new(Mutex::new(Utc::now() + chrono::Duration::seconds(180)));
    let clock = Arc::clone(&now);
    let sink = Arc::new(FailOnceSink {
        calls: AtomicUsize::new(0),
    });
    let worker = OutboxRelayWorker::new(Arc::new(PostgresOutboxSource::search()), sink.clone())
        .with_clock(move || clock.lock().expect("clock lock").to_owned());
    let ctx = WorkerCtx {
        pool: pool.clone(),
        name: "outbox_relay_search",
        domain: "search",
        holder: "relay-test".to_owned(),
        fencing: 1,
        cancel: CancellationToken::new(),
    };

    // when
    assert_eq!(worker.tick(&ctx).await.expect("first relay tick"), 1);
    assert_eq!(mp_server::worker::metrics::outbox_pending("search"), 1);
    let metrics = mp_server::monitoring::SystemMetrics::default();
    let body = actix_web::body::to_bytes(metrics.metrics_endpoint().await.into_body())
        .await
        .unwrap();
    let lag = std::str::from_utf8(&body)
        .unwrap()
        .lines()
        .find_map(|line| line.strip_prefix("mp_outbox_lag_seconds{domain=\"search\"} "))
        .expect("the pending retry still appears in the outbox lag gauge")
        .parse::<i64>()
        .unwrap();
    assert!(
        lag >= 180,
        "alert age must start at creation, not the next retry"
    );

    assert_eq!(worker.tick(&ctx).await.expect("early relay tick"), 0);
    assert_eq!(sink.calls.load(Ordering::SeqCst), 1);
    *now.lock().expect("clock lock") += chrono::Duration::seconds(1);
    assert_eq!(worker.tick(&ctx).await.expect("retry relay tick"), 1);

    // then
    #[derive(QueryableByName)]
    struct RetryRow {
        #[diesel(sql_type = diesel::sql_types::Integer)]
        attempts: i32,
        #[diesel(sql_type = diesel::sql_types::Timestamptz)]
        next_attempt_at: DateTime<Utc>,
        #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Timestamptz>)]
        processed_at: Option<DateTime<Utc>>,
    }
    let row = sql_query("SELECT attempts, next_attempt_at, processed_at FROM mp_search.search_outbox WHERE tenant_id = $1 AND doc_id = $2")
        .bind::<diesel::sql_types::Uuid, _>(tenant_id)
        .bind::<diesel::sql_types::Text, _>(doc_id)
        .get_result::<RetryRow>(&mut connection)
        .expect("read retried outbox row");
    assert_eq!(row.attempts, 1);
    assert_eq!(
        row.next_attempt_at,
        now.lock().expect("clock lock").to_owned()
    );
    assert!(row.processed_at.is_some());
    assert_eq!(sink.calls.load(Ordering::SeqCst), 2);
    assert_eq!(mp_server::worker::metrics::outbox_pending("search"), 0);
}

/// The release app role can write each shared outbox via its tenant transaction.
#[test]
fn domain_outbox_intents_commit_and_roll_back_as_a_single_app_transaction() {
    use diesel::connection::SimpleConnection;
    use mp_server::outbox::{NewAnalyticsOutbox, NewMailOutbox, NewWebhookOutbox, TenantTxConn};
    use mp_server::repository::RepositoryError;
    use serde_json::json;

    fn write(tx: &mut TenantTxConn<'_>) -> Result<(), RepositoryError> {
        let writer = PostgresOutboxWriter;
        writer.write_analytics(
            tx,
            NewAnalyticsOutbox {
                event: "release.published".into(),
                ts: Utc::now(),
                payload: json!({"version": 12}),
                dedup_key: Some("release-v12".into()),
            },
        )?;
        writer.write_webhook(
            tx,
            NewWebhookOutbox {
                client_id: "test-client".into(),
                event: "release.published".into(),
                event_id: Uuid::new_v4(),
                payload: json!({"version": 12}),
            },
        )?;
        writer.write_mail(
            tx,
            NewMailOutbox {
                to_addr: "operator@example.invalid".into(),
                template: "release_summary".into(),
                locale: "en-US".into(),
                params: json!({"version": 12}),
            },
        )
    }

    let pool = pg_test_db::fresh_pool("outbox_app_writer", 1);
    let mut conn = pool.get().expect("contract connection");
    let tenant = Uuid::now_v7();
    conn.batch_execute("SET ROLE mp_release_app").unwrap();
    let result = TenantTx::run_outbox(&mut conn, tenant, |tx| {
        write(tx)?;
        Err::<(), _>(RepositoryError::Validation("roll back every outbox".into()))
    });
    assert!(matches!(result, Err(RepositoryError::Validation(_))));
    conn.batch_execute("RESET ROLE").unwrap();

    let sources = [
        (PostgresOutboxSource::analytics(), "release.published"),
        (PostgresOutboxSource::webhook(), "release.published"),
        (PostgresOutboxSource::mail(), "release_summary"),
    ];
    for (source, _) in &sources {
        assert_eq!(source.pending_count(&mut conn).unwrap(), 0);
    }

    conn.batch_execute("SET ROLE mp_release_app").unwrap();
    TenantTx::run_outbox(&mut conn, tenant, write).expect("release app outbox insert");
    conn.batch_execute("RESET ROLE").unwrap();

    for (source, expected_kind) in sources {
        let due = source.fetch_due(&mut conn, Utc::now(), 10).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].tenant_id, Some(tenant));
        assert_eq!(due[0].kind, expected_kind);
    }
}

/// Worker registration uses the source's database role and stable lease name.
#[test]
fn each_relay_declares_its_lease_and_domain_roles() {
    use std::time::Duration;
    for (source, lease, domain) in [
        (
            PostgresOutboxSource::search(),
            "outbox_relay_search",
            "search",
        ),
        (
            PostgresOutboxSource::analytics(),
            "outbox_relay_analytics",
            "analytics",
        ),
        (
            PostgresOutboxSource::webhook(),
            "outbox_relay_webhook",
            "notify",
        ),
        (PostgresOutboxSource::mail(), "outbox_relay_mail", "notify"),
    ] {
        let relay = OutboxRelayWorker::new(
            Arc::new(source),
            Arc::new(FailOnceSink {
                calls: AtomicUsize::new(0),
            }),
        );
        assert_eq!(relay.name(), lease);
        assert_eq!(relay.domain(), domain);
        assert_eq!(relay.interval(), Duration::from_secs(1));
    }
}
