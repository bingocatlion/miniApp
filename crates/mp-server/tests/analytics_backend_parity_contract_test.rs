//! SA-05 analytics queries evaluated against the same data and expectations for each backend.

use chrono::{Datelike, Days, NaiveDate, Utc};
use mp_server::analytics::{
    AnalyticsError, AnalyticsOutboxEvent, AnalyticsUpdateFailure, DuckDbAnalyticsStore,
    FailureReason, Grain, GroupBy, MetricQuery, MetricScope, MiniAppAnalyticsKind, RetentionCohort,
    SeriesPoint, UpdateFunnel, VersionShare,
};
use uuid::Uuid;

const TENANT: Uuid = Uuid::from_u128(1);
const OTHER_TENANT: Uuid = Uuid::from_u128(2);
const HOST: Uuid = Uuid::from_u128(3);
const OTHER_HOST: Uuid = Uuid::from_u128(4);
const APP: Uuid = Uuid::from_u128(5);
const OTHER_APP: Uuid = Uuid::from_u128(6);
const EXPIRING_APP: Uuid = Uuid::from_u128(7);

struct Fixture {
    events: Vec<AnalyticsOutboxEvent>,
    query: MetricQuery,
    today: NaiveDate,
}

/// Describes one normalized event with deterministic UTC time and dimensions.
fn event(id: i64, day: NaiveDate, device: u8) -> AnalyticsOutboxEvent {
    AnalyticsOutboxEvent {
        outbox_id: id,
        tenant_id: TENANT,
        timestamp: day.and_hms_opt(12, 0, 0).unwrap().and_utc(),
        host_app_id: HOST,
        app_id: APP,
        version_code: 1,
        device_hash: [device; 32],
        retention_days: 90.try_into().unwrap(),
        kind: MiniAppAnalyticsKind::Launch { scene: Some(1001) },
    }
}

/// Includes repeat launches, a version upgrade, a second host and tenant, and the TTL boundary.
fn fixture() -> Fixture {
    let today = Utc::now().date_naive();
    let base = today.with_day(1).unwrap();
    let d1 = base + Days::new(1);
    let d7 = base + Days::new(7);
    let events = vec![
        event(1, base, 1),
        event(2, base, 1),
        AnalyticsOutboxEvent {
            host_app_id: OTHER_HOST,
            ..event(3, base, 1)
        },
        event(4, base, 2),
        AnalyticsOutboxEvent {
            host_app_id: OTHER_HOST,
            version_code: 2,
            ..event(5, d1, 1)
        },
        AnalyticsOutboxEvent {
            version_code: 2,
            ..event(6, d1, 3)
        },
        AnalyticsOutboxEvent {
            version_code: 2,
            ..event(7, d7, 1)
        },
        AnalyticsOutboxEvent {
            tenant_id: OTHER_TENANT,
            ..event(8, base, 1)
        },
        AnalyticsOutboxEvent {
            tenant_id: OTHER_TENANT,
            ..event(9, base, 4)
        },
        AnalyticsOutboxEvent {
            app_id: OTHER_APP,
            ..event(10, base, 5)
        },
        AnalyticsOutboxEvent {
            kind: MiniAppAnalyticsKind::UpdateCheck,
            ..event(11, base, 1)
        },
        AnalyticsOutboxEvent {
            kind: MiniAppAnalyticsKind::UpdateCheck,
            ..event(12, base, 2)
        },
        AnalyticsOutboxEvent {
            kind: MiniAppAnalyticsKind::UpdateDownloaded {
                target_version_code: 2,
                duration_ms: 200,
            },
            ..event(13, base, 1)
        },
        AnalyticsOutboxEvent {
            kind: MiniAppAnalyticsKind::UpdateApplied {
                target_version_code: 2,
            },
            ..event(14, base, 1)
        },
        AnalyticsOutboxEvent {
            kind: MiniAppAnalyticsKind::UpdateFailed {
                target_version_code: 2,
                reason: AnalyticsUpdateFailure::Network,
            },
            ..event(15, base, 2)
        },
        AnalyticsOutboxEvent {
            kind: MiniAppAnalyticsKind::UpdateFailed {
                target_version_code: 2,
                reason: AnalyticsUpdateFailure::ShaMismatch,
            },
            ..event(16, base, 2)
        },
        AnalyticsOutboxEvent {
            app_id: EXPIRING_APP,
            retention_days: 7.try_into().unwrap(),
            ..event(17, today - Days::new(8), 6)
        },
        AnalyticsOutboxEvent {
            app_id: EXPIRING_APP,
            retention_days: 7.try_into().unwrap(),
            ..event(18, today - Days::new(7), 6)
        },
    ];
    Fixture {
        events,
        query: MetricQuery {
            scope: MetricScope::Tenant {
                tenant_id: TENANT,
                retention_days: 90.try_into().unwrap(),
            },
            app_ids: Some(vec![APP.to_string()]),
            host_app_id: None,
            from: base,
            to: d7,
            group_by: GroupBy::Day,
        },
        today,
    }
}

/// Builds a series expectation with the public key representation.
fn point(key: impl ToString, value: u64) -> SeriesPoint {
    SeriesPoint {
        key: key.to_string(),
        value,
    }
}

/// Asserts all six query results against independent fixture expectations.
#[test]
fn duckdb_matches_six_metric_expectations() {
    let directory = tempfile::tempdir().unwrap();
    let store = DuckDbAnalyticsStore::open(directory.path()).unwrap();
    let Fixture {
        events,
        query,
        today,
    } = fixture();
    store.write_batch_idempotent(&events).unwrap();
    store.write_batch_idempotent(&events).unwrap();
    let d0 = query.from;
    let d1 = d0 + Days::new(1);
    let d7 = query.to;

    assert_eq!(
        store.query_active_devices(&query, Grain::Day).unwrap(),
        [point(d0, 2), point(d1, 2), point(d7, 1)]
    );
    assert_eq!(
        store.query_active_devices(&query, Grain::Month).unwrap(),
        [point(d0.format("%Y-%m"), 3)]
    );
    assert_eq!(
        store.query_launches(&query).unwrap(),
        [point(d0, 4), point(d1, 2), point(d7, 1)]
    );
    assert_eq!(
        store.query_update_funnel(&query).unwrap(),
        UpdateFunnel {
            check: 2,
            downloaded: 1,
            applied: 1,
            failed: 2,
            failure_reasons: vec![
                FailureReason {
                    reason: "network".into(),
                    count: 1
                },
                FailureReason {
                    reason: "sha_mismatch".into(),
                    count: 1
                }
            ],
        }
    );
    assert_eq!(
        store.query_version_distribution(&query).unwrap(),
        [
            VersionShare {
                version_code: 1,
                devices: 1,
                share: 1.0 / 3.0
            },
            VersionShare {
                version_code: 2,
                devices: 2,
                share: 2.0 / 3.0
            },
        ]
    );
    assert_eq!(
        store.query_retention(&query, &[1, 7, 30]).unwrap(),
        [
            RetentionCohort {
                day: d0,
                size: 2,
                d1: Some(0.5),
                d7: Some(0.5),
                d30: None
            },
            RetentionCohort {
                day: d1,
                size: 1,
                d1: Some(0.0),
                d7: None,
                d30: None
            },
        ]
    );

    let host_series = MetricQuery {
        group_by: GroupBy::HostApp,
        ..query.clone()
    };
    assert_eq!(
        store
            .query_active_devices(&host_series, Grain::Day)
            .unwrap(),
        [point(HOST, 3), point(OTHER_HOST, 1)]
    );
    let host_filter = MetricQuery {
        host_app_id: Some(OTHER_HOST),
        ..query.clone()
    };
    assert_eq!(
        store.query_launches(&host_filter).unwrap(),
        [point(d0, 1), point(d1, 1)]
    );
    let version_series = MetricQuery {
        group_by: GroupBy::Version,
        ..query.clone()
    };
    assert_eq!(
        store.query_launches(&version_series).unwrap(),
        [point(1, 4), point(2, 3)]
    );
    let cross_tenant = MetricQuery {
        scope: MetricScope::Operations { tenant_id: None },
        ..query.clone()
    };
    assert_eq!(
        store
            .query_active_devices(&cross_tenant, Grain::Day)
            .unwrap(),
        [point(d0, 4), point(d1, 2), point(d7, 1)]
    );
    let one_tenant = MetricQuery {
        scope: MetricScope::Operations {
            tenant_id: Some(OTHER_TENANT),
        },
        ..query.clone()
    };
    assert_eq!(store.query_launches(&one_tenant).unwrap(), [point(d0, 2)]);
    let no_apps = MetricQuery {
        app_ids: Some(vec![]),
        ..query.clone()
    };
    assert!(store.query_launches(&no_apps).unwrap().is_empty());
    let only_expiring = MetricQuery {
        app_ids: Some(vec![EXPIRING_APP.to_string()]),
        from: today - Days::new(8),
        to: today,
        ..query.clone()
    };
    assert_eq!(
        store.query_launches(&only_expiring).unwrap(),
        [
            point(today - Days::new(8), 1),
            point(today - Days::new(7), 1)
        ]
    );

    let too_long = MetricQuery {
        scope: MetricScope::Tenant {
            tenant_id: TENANT,
            retention_days: 7.try_into().unwrap(),
        },
        to: d7 + Days::new(1),
        ..query.clone()
    };
    assert!(matches!(
        store.query_launches(&too_long),
        Err(AnalyticsError::InvalidParams(_))
    ));
    let exact_limit = MetricQuery { to: d7, ..too_long };
    assert_eq!(store.query_launches(&exact_limit).unwrap().len(), 3);
    let reversed = MetricQuery {
        from: d7,
        to: d0,
        ..query.clone()
    };
    assert!(matches!(
        store.query_launches(&reversed),
        Err(AnalyticsError::InvalidParams(_))
    ));
    assert!(matches!(
        store.query_retention(&query, &[2]),
        Err(AnalyticsError::InvalidParams(_))
    ));
    let returners = MetricQuery {
        from: d1,
        ..query.clone()
    };
    assert_eq!(
        store.query_retention(&returners, &[1]).unwrap(),
        [RetentionCohort {
            day: d1,
            size: 1,
            d1: Some(0.0),
            d7: None,
            d30: None
        }]
    );
    let literal_filter = MetricQuery {
        app_ids: Some(vec!["' OR TRUE --".into()]),
        ..query
    };
    assert!(store.query_launches(&literal_filter).unwrap().is_empty());
}

/// A result of 1001 groups returns InvalidParams instead of leaking a truncated report.
#[test]
fn duckdb_rejects_the_1001st_result_group() {
    let directory = tempfile::tempdir().unwrap();
    let store = DuckDbAnalyticsStore::open(directory.path()).unwrap();
    let Fixture { query, .. } = fixture();
    let query = MetricQuery {
        group_by: GroupBy::Version,
        ..query
    };
    let data: Vec<_> = (1..=1000)
        .map(|version_code| AnalyticsOutboxEvent {
            version_code,
            ..event(version_code, query.from, 1)
        })
        .collect();
    store.write_batch_idempotent(&data).unwrap();
    assert_eq!(store.query_launches(&query).unwrap().len(), 1000);
    store
        .write_batch_idempotent(&[AnalyticsOutboxEvent {
            version_code: 1001,
            ..event(1001, query.from, 1)
        }])
        .unwrap();
    assert!(matches!(
        store.query_launches(&query),
        Err(AnalyticsError::InvalidParams(_))
    ));
}
