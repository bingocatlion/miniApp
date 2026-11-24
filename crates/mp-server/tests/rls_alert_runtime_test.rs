//! A-RLS-UNSET observes actual PostgreSQL policy failures through the service pool.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use actix_web::{test, web, App};
use diesel::{connection::SimpleConnection, sql_query, RunQueryDsl};
use mp_server::repository::diesel_impl::sql_audit::SqlCapture;
use mp_server::{db, monitoring};
use std::sync::Arc;

/// Confirms the metrics observer survives SQL capture and preserves normal RLS behavior.
#[actix_web::test]
async fn counts_only_writes_rejected_for_missing_tenant_context() {
    let url = pg_test_db::fresh_database_url("rls_alert");
    // This test is isolated in its own binary. The normal pool reads the fixture URL.
    std::env::set_var("DATABASE_URL", url);
    let metrics = Arc::new(monitoring::SystemMetrics::default());
    db::attach_system_metrics(metrics.clone());
    let app = test::init_service(
        App::new()
            .app_data(web::Data::from(metrics))
            .configure(|cfg| monitoring::configure_with_path(cfg, "/metrics")),
    )
    .await;
    let scrape = || async {
        let req = test::TestRequest::get().uri("/metrics").to_request();
        let body = test::call_and_read_body(&app, req).await;
        String::from_utf8(body.to_vec()).unwrap()
    };
    let before = scrape().await;

    tokio::task::spawn_blocking(|| {
        let pool = db::establish_connection_pool().unwrap();
        let mut conn = pool.get().unwrap();
        const WRITE: &str = "INSERT INTO mp_platform.async_job (tenant_id, kind, params)
            VALUES ('11111111-1111-1111-1111-111111111111', 'fixture', '{}')";
        conn.batch_execute("SET ROLE mp_platform_app").unwrap();
        assert_eq!(
            sql_query("DELETE FROM mp_platform.async_job")
                .execute(&mut conn)
                .unwrap(),
            0
        );
        let capture = SqlCapture::install(&mut conn);
        let denial = sql_query(WRITE).execute(&mut conn).unwrap_err();
        assert!(
            denial.to_string().contains("row-level security"),
            "{denial}"
        );
        assert!(capture
            .finish(&mut conn)
            .iter()
            .any(|sql| sql.starts_with(WRITE)));
        conn.batch_execute("SET ab.tenant_id = ''").unwrap();
        let denial = sql_query(WRITE).execute(&mut conn).unwrap_err();
        assert!(
            denial.to_string().contains("row-level security"),
            "{denial}"
        );

        conn.batch_execute("SET ab.tenant_id = '22222222-2222-2222-2222-222222222222'")
            .unwrap();
        let mismatch = sql_query(WRITE).execute(&mut conn).unwrap_err();
        assert!(
            mismatch.to_string().contains("row-level security"),
            "{mismatch}"
        );
        conn.batch_execute("SET ab.tenant_id = '11111111-1111-1111-1111-111111111111'")
            .unwrap();
        assert_eq!(sql_query(WRITE).execute(&mut conn).unwrap(), 1);

        conn.batch_execute("RESET ab.tenant_id; SET ROLE mp_platform_worker")
            .unwrap();
        assert_eq!(sql_query(WRITE).execute(&mut conn).unwrap(), 1);

        conn.batch_execute("SET ROLE mp_saas_app").unwrap();
        let denial = sql_query(
            "INSERT INTO public.tenants (id, name, domain)
             VALUES ('33333333-3333-3333-3333-333333333333', 'fixture', 'fixture.test')",
        )
        .execute(&mut conn)
        .unwrap_err();
        assert!(
            denial.to_string().contains("row-level security"),
            "{denial}"
        );
        let denial = sql_query(
            "INSERT INTO mp_saas.tenant_i18n_override (tenant_id, locale, key, value)
             VALUES ('33333333-3333-3333-3333-333333333333', 'en', 'example', 'Example')",
        )
        .execute(&mut conn)
        .unwrap_err();
        assert!(
            denial.to_string().contains("row-level security"),
            "{denial}"
        );
    })
    .await
    .unwrap();

    let after = scrape().await;
    let name = "mp_db_rls_unset_rejections_total";
    assert!(
        before
            .lines()
            .any(|line| line == format!(r#"{name}{{domain="platform"}} 0"#)),
        "a zero baseline is required so Prometheus can see the first denial"
    );
    assert!(
        after
            .lines()
            .any(|line| line == format!(r#"{name}{{domain="platform"}} 3"#)),
        "both class A denials and the public class B denial should count"
    );
    assert!(
        after
            .lines()
            .any(|line| line == format!(r#"{name}{{domain="saas"}} 1"#)),
        "denials must be attributed to the target schema"
    );
}
