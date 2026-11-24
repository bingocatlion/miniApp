//! PostgreSQL contract for lease-protected search outbox delivery.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use chrono::{DateTime, TimeDelta, Utc};
use diesel::connection::SimpleConnection;
use diesel::sql_types::{BigInt, Integer, Nullable, Text, Timestamptz, Uuid as SqlUuid};
use diesel::{sql_query, QueryableByName, RunQueryDsl};
use mp_server::db::DbConnection;
use mp_server::search::queue::{
    process_due, rebuild_changes, rebuild_checkpoint, BatchDisposition, RowDisposition,
    MAX_SEARCH_BATCH, SEARCH_MAX_ATTEMPTS,
};
use mp_server::search_index::IndexKind;
use mp_server::worker::{WorkerCtx, WorkerError};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// Prepares a real lease that fences the search worker's transaction.
fn fixture(name: &str) -> WorkerCtx {
    let pool = pg_test_db::fresh_pool(name, 3);
    sql_query(
        "INSERT INTO mp_platform.worker_lease(name, holder, expires_at, fencing)
         VALUES ('search_indexer', 'contract', now() + interval '5 minutes', 1)",
    )
    .execute(&mut pool.get().unwrap())
    .unwrap();
    WorkerCtx {
        pool,
        name: "search_indexer",
        domain: "search",
        holder: "contract".into(),
        fencing: 1,
        cancel: CancellationToken::new(),
    }
}

#[derive(QueryableByName)]
struct Attempt {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Integer)]
    attempts: i32,
    #[diesel(sql_type = Timestamptz)]
    next_attempt_at: DateTime<Utc>,
    #[diesel(sql_type = Nullable<Timestamptz>)]
    processed_at: Option<DateTime<Utc>>,
}

/// Reads the persisted attempt state for every queued row.
fn attempts(conn: &mut DbConnection) -> Vec<Attempt> {
    sql_query(
        "SELECT id, attempts, next_attempt_at, processed_at
         FROM mp_search.search_outbox ORDER BY id",
    )
    .load(conn)
    .unwrap()
}

/// Enqueues a projection intent that is eligible at the supplied timestamp.
fn enqueue(conn: &mut DbConnection, tenant: Uuid, due: DateTime<Utc>) {
    sql_query(
        "INSERT INTO mp_search.search_outbox(tenant_id, index, doc_id, op, generation, next_attempt_at)
         VALUES ($1, 'miniapps', $2, 'upsert', nextval('mp_search.generation_seq'), $3)",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(Uuid::new_v4().to_string())
    .bind::<Timestamptz, _>(due)
    .execute(conn)
    .unwrap();
}

/// Reads the committed watermark for the current tenant's mini-app index.
fn watermark(conn: &mut DbConnection, tenant: Uuid) -> Option<i64> {
    #[derive(QueryableByName)]
    struct Watermark {
        #[diesel(sql_type = BigInt)]
        watermark: i64,
    }

    sql_query(
        "SELECT watermark FROM mp_search.index_state WHERE tenant_id = $1 AND index = 'miniapps'",
    )
    .bind::<SqlUuid, _>(tenant)
    .load::<Watermark>(conn)
    .unwrap()
    .first()
    .map(|state| state.watermark)
}

/// The worker fences late commits below a checkpoint and replays processed and pending rows in order.
#[test]
fn should_replay_a_committed_watermark_across_concurrent_outbox_writes() {
    let pool = pg_test_db::fresh_pool("rebuild_replay", 3);
    let mut older = pool.get().unwrap();
    let mut writer = pool.get().unwrap();
    let mut reader = pool.get().unwrap();
    reader.batch_execute("SET ROLE mp_search_worker").unwrap();
    assert_eq!(rebuild_checkpoint(&mut reader).unwrap(), 0);
    reader
        .build_transaction()
        .repeatable_read()
        .run::<_, diesel::result::Error, _>(|conn| {
            assert!(rebuild_checkpoint(conn).is_err());
            Ok(())
        })
        .unwrap();

    let now = Utc::now();
    let tenant = Uuid::from_u128(91);
    let other = Uuid::from_u128(92);
    older.batch_execute("BEGIN").unwrap();
    enqueue(&mut older, tenant, now);
    enqueue(&mut writer, tenant, now);
    enqueue(&mut writer, tenant, now);
    enqueue(&mut writer, other, now);
    writer
        .batch_execute(
            "UPDATE mp_search.search_outbox SET processed_at = now() WHERE id = 2;
             UPDATE mp_search.search_outbox SET index = 'orgs' WHERE id = 3;",
        )
        .unwrap();

    assert!(rebuild_checkpoint(&mut reader).is_err());
    older.batch_execute("COMMIT").unwrap();
    let before = rebuild_checkpoint(&mut reader).unwrap();
    assert_eq!(before, 4);

    sql_query(
        "INSERT INTO mp_search.search_outbox (tenant_id, index, doc_id, op, generation)
         SELECT $1, 'miniapps', $2, 'delete', nextval('mp_search.generation_seq')
         FROM generate_series(1, $3)",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(Uuid::from_u128(93).to_string())
    .bind::<Integer, _>(MAX_SEARCH_BATCH as i32 + 1)
    .execute(&mut writer)
    .unwrap();

    let earlier = rebuild_changes(&mut reader, tenant, IndexKind::MiniApps, 0, before).unwrap();
    assert_eq!(earlier.iter().map(|row| row.id).collect::<Vec<_>>(), [1, 2]);
    let after = rebuild_checkpoint(&mut reader).unwrap();
    assert_eq!(after, before + MAX_SEARCH_BATCH as i64 + 1);
    let first = rebuild_changes(&mut reader, tenant, IndexKind::MiniApps, before, after).unwrap();
    assert_eq!(first.len(), MAX_SEARCH_BATCH);
    assert_eq!(first[0].id, before + 1);
    assert!(first.iter().all(|row| row.op == "delete"));
    let next = rebuild_changes(
        &mut reader,
        tenant,
        IndexKind::MiniApps,
        first.last().unwrap().id,
        after,
    )
    .unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].id, after);
    assert!(
        rebuild_changes(&mut reader, tenant, IndexKind::MiniApps, after, after)
            .unwrap()
            .is_empty()
    );
}

/// The entire due batch is rescheduled without attempts, then delivered when due again.
#[tokio::test]
async fn outage_is_durably_deferred_and_replayed_without_attempts() {
    let ctx = fixture("search_queue_outage");
    let tenant = Uuid::new_v4();
    let now = DateTime::from_timestamp(Utc::now().timestamp(), 0).unwrap();
    let mut conn = ctx.pool.get().unwrap();
    enqueue(&mut conn, tenant, now);
    enqueue(&mut conn, tenant, now);

    let outage = process_due(
        &ctx,
        move || now,
        |_, rows| {
            assert_eq!(rows.len(), 2);
            assert!(rows[0].id < rows[1].id);
            Ok(BatchDisposition::Unavailable)
        },
    )
    .await
    .unwrap();
    assert_eq!(
        (outage.selected, outage.applied, outage.deferred),
        (2, 0, 2)
    );
    let rows = attempts_after_outage(&mut conn, now);
    assert_eq!(watermark(&mut conn, tenant), None);

    let early = process_due(
        &ctx,
        move || now + TimeDelta::seconds(1),
        |_, _| panic!("deferred rows cannot be dispatched before their due time"),
    )
    .await
    .unwrap();
    assert_eq!(early.selected, 0);

    let resume_at = rows[0].next_attempt_at;
    let recovered = process_due(
        &ctx,
        move || resume_at,
        |_, rows| {
            assert_eq!(rows.len(), 2);
            Ok(BatchDisposition::Resolved(vec![
                RowDisposition::Applied;
                rows.len()
            ]))
        },
    )
    .await
    .unwrap();
    assert_eq!(
        (recovered.selected, recovered.applied, recovered.deferred),
        (2, 2, 0)
    );
    let done = attempts(&mut conn);
    assert!(done
        .iter()
        .all(|row| row.attempts == 0 && row.processed_at.is_some()));
    assert_eq!(watermark(&mut conn, tenant), done.last().map(|row| row.id));
}

/// Verifies the durable retry boundary before replaying the selected fixture.
fn attempts_after_outage(conn: &mut DbConnection, now: DateTime<Utc>) -> Vec<Attempt> {
    let rows = attempts(conn);
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter().all(|row| row.attempts == 0
            && row.processed_at.is_none()
            && row.next_attempt_at == now + TimeDelta::seconds(30)),
        "backend outage must leave all rows pending without consuming attempts"
    );
    rows
}

/// Successful rows advance the watermark while failed rows follow their own retry history.
#[tokio::test]
async fn records_retry_and_dead_letter_without_acknowledging_failures() {
    let ctx = fixture("search_queue_mixed");
    let tenant = Uuid::new_v4();
    let now = DateTime::from_timestamp(Utc::now().timestamp(), 0).unwrap();
    let mut conn = ctx.pool.get().unwrap();
    for _ in 0..3 {
        enqueue(&mut conn, tenant, now);
    }
    sql_query(
        "UPDATE mp_search.search_outbox SET attempts = $1
         WHERE id = (SELECT max(id) FROM mp_search.search_outbox)",
    )
    .bind::<Integer, _>(SEARCH_MAX_ATTEMPTS - 1)
    .execute(&mut conn)
    .unwrap();
    let completed = now + TimeDelta::seconds(5);
    let clock = std::sync::atomic::AtomicUsize::new(0);

    let result = process_due(
        &ctx,
        move || {
            if clock.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
                now
            } else {
                completed
            }
        },
        move |conn, rows| {
            #[derive(QueryableByName)]
            struct Role {
                #[diesel(sql_type = Text)]
                role: String,
            }
            let current =
                sql_query("SELECT current_user::text AS role").get_result::<Role>(conn)?;
            assert_eq!(current.role, "mp_search_worker");
            assert!(rows
                .iter()
                .all(|row| row.tenant_id == tenant && row.index == "miniapps"));
            Ok(BatchDisposition::Resolved(vec![
                RowDisposition::Applied,
                RowDisposition::Retry,
                RowDisposition::Retry,
            ]))
        },
    )
    .await
    .unwrap();
    assert_eq!(
        (
            result.selected,
            result.applied,
            result.retried,
            result.dead_lettered
        ),
        (3, 1, 1, 1)
    );
    let rows = attempts(&mut conn);
    assert_eq!(watermark(&mut conn, tenant), Some(rows[0].id));
    assert_eq!(
        (rows[0].attempts, rows[0].processed_at),
        (0, Some(completed))
    );
    assert_eq!((rows[1].attempts, rows[1].processed_at), (1, None));
    assert_eq!(rows[1].next_attempt_at, completed + TimeDelta::seconds(1));
    assert_eq!(
        (rows[2].attempts, rows[2].processed_at),
        (SEARCH_MAX_ATTEMPTS, Some(completed))
    );
}

/// Only the live lease may dispatch rows, and locked work is passed by the bounded claim.
#[tokio::test]
async fn stale_lease_is_rejected_and_live_tick_skips_locked_rows() {
    let ctx = fixture("search_queue_fence");
    let tenant = Uuid::new_v4();
    let now = DateTime::from_timestamp(Utc::now().timestamp(), 0).unwrap();
    let mut conn = ctx.pool.get().unwrap();
    sql_query(
        "INSERT INTO mp_search.search_outbox(tenant_id, index, doc_id, op, generation, next_attempt_at)
         SELECT $1, 'miniapps', gen_random_uuid()::text, 'upsert', nextval('mp_search.generation_seq'), $2
         FROM generate_series(1, $3)",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Timestamptz, _>(now)
    .bind::<Integer, _>(MAX_SEARCH_BATCH as i32 + 2)
    .execute(&mut conn)
    .unwrap();
    let mut stale = ctx.clone();
    stale.fencing -= 1;
    stale.cancel = CancellationToken::new();
    assert!(matches!(
        process_due(
            &stale,
            move || now,
            |_, _| panic!("stale lease dispatched search work")
        )
        .await,
        Err(WorkerError::LeaseLost)
    ));
    assert!(stale.cancel.is_cancelled());

    conn.batch_execute(
        "BEGIN; SELECT id FROM mp_search.search_outbox ORDER BY id LIMIT 1 FOR UPDATE",
    )
    .unwrap();
    let result = process_due(
        &ctx,
        move || now,
        |_, selected| {
            assert_eq!(selected.len(), MAX_SEARCH_BATCH);
            assert_eq!(selected[0].id, 2);
            Ok(BatchDisposition::Resolved(vec![
                RowDisposition::Applied;
                selected.len()
            ]))
        },
    )
    .await
    .unwrap();
    conn.batch_execute("ROLLBACK").unwrap();
    assert_eq!(result.applied, MAX_SEARCH_BATCH);
    let rows = attempts(&mut conn);
    assert_eq!(
        rows.iter().filter(|row| row.processed_at.is_none()).count(),
        2
    );
    assert_eq!(
        watermark(&mut conn, tenant),
        Some(rows[MAX_SEARCH_BATCH].id)
    );
}
