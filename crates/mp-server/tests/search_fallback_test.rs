//! SA-03 contract for tenant-scoped PostgreSQL fallback.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::connection::SimpleConnection;
use mp_server::{
    db::DbPool,
    errors::ErrorCode,
    search::{
        filter_builder::{AllowedField, FilterBuilder},
        models::SearchRequest,
        query::MiniAppSearch,
    },
};
use uuid::Uuid;

const TENANT: Uuid = Uuid::from_u128(101);
const MEMBER_ORG: Uuid = Uuid::from_u128(201);
const HOST: Uuid = Uuid::from_u128(301);

/// Migrates a disposable database and checks out the console role without worker access.
fn console_pool() -> DbPool {
    let pool = pg_test_db::fresh_pool("search_fallback", 1);
    pool.get()
        .unwrap()
        .batch_execute(include_str!("fixtures/search_fallback.sql"))
        .unwrap();
    pool
}

/// Builds a keyword request scoped to one authenticated tenant.
fn request(keyword: &str) -> SearchRequest {
    SearchRequest::new("untrusted-index", keyword).with_filter(FilterBuilder::new(TENANT))
}

/// Disabled and unavailable engine behavior stays isolated by surface and tenant.
#[tokio::test]
async fn should_fall_back_only_for_console_search() {
    let pool = console_pool();
    let service = MiniAppSearch::disabled();

    for (keyword, expected) in [
        ("specific", "mp_app_fallback"),
        ("%_\\", "mp_app_fallback"),
        ("%", "mp_app_fallback"),
        ("_", "mp_app_fallback"),
        ("\\", "mp_app_fallback"),
        ("天気", "mp_app_fallback"),
        ("mp_app_fallback", "mp_app_fallback"),
        ("LITERAL-A", "mp_app_fallback"),
    ] {
        let page = service.console(&pool, &request(keyword)).await.unwrap();
        assert!(page.fallback);
        assert_eq!(page.result.total_hits, 1, "{keyword}");
        assert_eq!(page.result.hits[0]["app_id"], expected, "{keyword}");
        assert_eq!(page.result.hits[0]["updated_at"], 1_700_000_000);
        assert!(page.result.hits[0].get("app_secret_hash").is_none());
        assert_eq!(serde_json::to_value(&page).unwrap()["fallback"], true);
    }
    assert_eq!(
        service
            .distribution(&request("specific"))
            .await
            .unwrap_err(),
        ErrorCode::SearchDisabled
    );

    let mut paged = request("weather");
    paged.per_page = 100;
    let first = service.console(&pool, &paged).await.unwrap().result;
    assert_eq!(first.total_hits, 24);
    assert_eq!(first.per_page, 20);
    assert_eq!(first.hits.len(), 20);
    assert_eq!(first.hits[0]["app_id"], "fallback_ranked");
    paged.page = 2;
    let second = service.console(&pool, &paged).await.unwrap().result;
    assert_eq!(second.hits.len(), 4);
    assert!(second.hits.iter().all(|hit| !first.hits.contains(hit)));
    paged.page = 3;
    let empty = service.console(&pool, &paged).await.unwrap().result;
    assert_eq!(empty.total_hits, 24);
    assert!(empty.hits.is_empty());

    let member = MEMBER_ORG.to_string();
    let orgs = [member.as_str(), "f52d67e0-ff7c-4764-8917-92b4c0292db1"];
    let scope = FilterBuilder::new(TENANT)
        .and_any_of(AllowedField::OrgId, &orgs)
        .unwrap()
        .and_eq(AllowedField::Listing, "listed")
        .unwrap()
        .and_eq(AllowedField::Category, "utility")
        .unwrap()
        .and_eq(AllowedField::State, "active")
        .unwrap()
        .and_eq(AllowedField::HostAppIds, &HOST.to_string())
        .unwrap();
    let scoped = request("scope").with_filter(scope);
    let page = service.console(&pool, &scoped).await.unwrap();
    assert_eq!(page.result.total_hits, 1);
    assert_eq!(page.result.hits[0]["app_id"], "mp_app_fallback");

    let mut invalid_page = request("specific");
    invalid_page.page = 0;
    for invalid in [
        SearchRequest::new("untrusted-index", "specific"),
        request(" "),
        request(&"x".repeat(65)),
        invalid_page,
    ] {
        assert_eq!(
            service.console(&pool, &invalid).await.unwrap_err(),
            ErrorCode::InvalidParams
        );
        assert_eq!(
            service.distribution(&invalid).await.unwrap_err(),
            ErrorCode::SearchDisabled
        );
    }

    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    assert_unavailable_engines(&pool).await;

    let response = mp_server::monitoring::SystemMetrics::default()
        .metrics_endpoint()
        .await;
    let body = actix_web::body::to_bytes(response.into_body())
        .await
        .unwrap();
    let samples: std::collections::BTreeSet<_> = std::str::from_utf8(&body)
        .unwrap()
        .lines()
        .filter(|line| line.starts_with("mp_search_queries_total{"))
        .collect();
    let expected = [
        r#"mp_search_queries_total{surface="console",engine="none",fallback="true"} 12"#,
        #[cfg(feature = "search-typesense")]
        r#"mp_search_queries_total{surface="console",engine="typesense",fallback="true"} 1"#,
        #[cfg(feature = "search-typesense")]
        r#"mp_search_queries_total{surface="dist",engine="typesense",fallback="false"} 1"#,
        #[cfg(feature = "search-meilisearch")]
        r#"mp_search_queries_total{surface="console",engine="meilisearch",fallback="true"} 1"#,
        #[cfg(feature = "search-meilisearch")]
        r#"mp_search_queries_total{surface="dist",engine="meilisearch",fallback="false"} 1"#,
    ]
    .into_iter()
    .collect();
    assert_eq!(samples, expected);
}

/// An unavailable network endpoint leads to 3501 only on the distribution surface.
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
async fn assert_unavailable_engines(pool: &DbPool) {
    use mp_server::search::{
        client::SearchClient,
        config::{SearchBackend, SearchConfig},
    };
    use std::{net::TcpListener, sync::Arc};

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    for backend in [
        #[cfg(feature = "search-typesense")]
        SearchBackend::Typesense,
        #[cfg(feature = "search-meilisearch")]
        SearchBackend::Meilisearch,
    ] {
        let engine = SearchClient::configured(
            SearchConfig::default(),
            backend,
            Some(&url),
            Some("fixture"),
        )
        .await
        .unwrap();
        let service = MiniAppSearch::with_engine("sa03_", Arc::new(engine));
        let invalid = SearchRequest::new("untrusted-index", "specific");
        assert_eq!(
            service.distribution(&invalid).await.unwrap_err(),
            ErrorCode::InvalidParams
        );
        let query = request("天気");
        let page = service.console(pool, &query).await.unwrap();
        assert!(page.fallback, "{backend:?}");
        assert_eq!(page.result.hits[0]["app_id"], "mp_app_fallback");
        assert_eq!(
            service.distribution(&query).await.unwrap_err(),
            ErrorCode::SearchUnavailable
        );
    }
}
