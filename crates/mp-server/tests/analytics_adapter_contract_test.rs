//! f4 10.3: the disabled analytics backend obeys the shared writer and reader contracts.

use chrono::Utc;
use mp_server::analytics::{
    AnalyticsError, AnalyticsEvent, AnalyticsOutboxEvent, AnalyticsReader, AnalyticsWriter, Grain,
    GroupBy, MetricQuery, MetricScope, MiniAppAnalyticsKind, NoopAnalytics,
    NormalizedAnalyticsEvent,
};
use uuid::Uuid;

/// A disabled sink accepts normalized events without requiring a database.
#[tokio::test]
async fn noop_discards_outbox_batches_and_reports_ready() {
    let writer: &dyn AnalyticsWriter = &NoopAnalytics;
    let event = AnalyticsOutboxEvent {
        outbox_id: 1,
        tenant_id: Uuid::from_u128(1),
        timestamp: Utc::now(),
        host_app_id: Uuid::from_u128(2),
        app_id: Uuid::from_u128(3),
        version_code: 1,
        device_hash: [1; 32],
        retention_days: 7.try_into().unwrap(),
        kind: MiniAppAnalyticsKind::Launch { scene: None },
    };
    let event = NormalizedAnalyticsEvent::from(&event);
    writer
        .write_batch_idempotent(std::slice::from_ref(&event))
        .await
        .unwrap();
    assert!(matches!(
        writer.write_batch_idempotent(&[event.clone(), event]).await,
        Err(AnalyticsError::Write(_))
    ));
    writer
        .write(&AnalyticsEvent::UserActivity {
            tenant_id: Uuid::from_u128(1),
            platform_id: None,
            user_id: 42,
            timestamp: Utc::now(),
        })
        .await
        .unwrap();
    writer.health().await.unwrap();
}

/// Disabled queries report unavailable results for both API generations.
#[tokio::test]
async fn noop_never_represents_disabled_reports_as_zero_activity() {
    let reader: &dyn AnalyticsReader = &NoopAnalytics;
    let today = Utc::now().date_naive();
    let query = MetricQuery {
        scope: MetricScope::Operations { tenant_id: None },
        app_ids: None,
        host_app_id: None,
        from: today,
        to: today,
        group_by: GroupBy::Day,
    };
    assert!(matches!(
        reader.query_dau(Uuid::from_u128(1), None, today).await,
        Err(AnalyticsError::Configuration(_))
    ));
    assert!(matches!(
        reader.query_active_devices(&query, Grain::Day).await,
        Err(AnalyticsError::Configuration(_))
    ));
    assert!(matches!(
        reader.query_launches(&query).await,
        Err(AnalyticsError::Configuration(_))
    ));
    assert!(matches!(
        reader.query_update_funnel(&query).await,
        Err(AnalyticsError::Configuration(_))
    ));
    assert!(matches!(
        reader.query_version_distribution(&query).await,
        Err(AnalyticsError::Configuration(_))
    ));
    assert!(matches!(
        reader.query_retention(&query, &[1, 7, 30]).await,
        Err(AnalyticsError::Configuration(_))
    ));
}
