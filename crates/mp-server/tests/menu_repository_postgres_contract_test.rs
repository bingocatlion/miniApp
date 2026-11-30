//! Ported from the upstream PostgreSQL contract test (migration S2, decision Q7-A): same assertions and the same
//! setup SQL, run against a throwaway, fully migrated PostgreSQL database (tests/support/pg_test_db.rs) with
//! foreign-key enforcement relaxed exactly like PostgreSQL's default `foreign_keys = OFF`.
#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use mp_server::repository::diesel_impl::DieselMenuRepository;
use mp_server::repository::{MenuRepository, NewMenuEntity};
use mp_server::services::MenuService;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tracing_subscriber::fmt::MakeWriter;
use uuid::Uuid;

#[derive(Clone, Default)]
struct CapturedLogs {
    bytes: Arc<Mutex<Vec<u8>>>,
}

impl CapturedLogs {
    fn text(&self) -> String {
        let bytes = self.bytes.lock().expect("captured logs mutex poisoned");
        String::from_utf8(bytes.clone()).expect("captured logs should be utf-8")
    }
}

struct CapturedLogWriter {
    bytes: Arc<Mutex<Vec<u8>>>,
}

impl Write for CapturedLogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.bytes
            .lock()
            .expect("captured logs mutex poisoned")
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for CapturedLogs {
    type Writer = CapturedLogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        CapturedLogWriter {
            bytes: Arc::clone(&self.bytes),
        }
    }
}

/// Original PostgreSQL setup SQL (tables already exist from migrations; seed rows are inserted).
const SETUP_SQL: &str = r#"
            CREATE TABLE IF NOT EXISTS public.routers (
                id BIGSERIAL PRIMARY KEY,
                tenant_id TEXT,
                parent_id INTEGER NOT NULL DEFAULT 0,
                path VARCHAR(255) NOT NULL,
                name VARCHAR(255) NOT NULL,
                component VARCHAR(255),
                redirect VARCHAR(255),
                title VARCHAR(255) NOT NULL,
                icon VARCHAR(50),
                order_no INTEGER NOT NULL DEFAULT 0,
                status INTEGER NOT NULL DEFAULT 1,
                hide_menu BOOLEAN NOT NULL DEFAULT FALSE,
                hide_breadcrumb BOOLEAN NOT NULL DEFAULT FALSE,
                hide_children_in_menu BOOLEAN NOT NULL DEFAULT FALSE,
                affix BOOLEAN NOT NULL DEFAULT FALSE,
                frame_src VARCHAR(500),
                permission_code VARCHAR(100),
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                deleted_at TEXT
            );
            "#;

fn pg_pool() -> mp_server::db::DbPool {
    // max_size(1) is kept so slow-query tests can hold the only connection.
    pg_test_db::fresh_pool_with_setup("menu_repository_post", 1, SETUP_SQL)
}

/// Existing platform and tenant menus must not advertise retired IM features.
#[tokio::test]
async fn should_exclude_retired_im_routes_from_existing_navigation() {
    /// Stores a menu in the same repository used by the console.
    async fn add_menu(
        repo: &DieselMenuRepository,
        tenant_id: Option<Uuid>,
        parent_id: i32,
        path: &str,
    ) -> i32 {
        repo.create(NewMenuEntity {
            tenant_id,
            parent_id,
            path: path.into(),
            name: path.into(),
            component: None,
            redirect: None,
            title: path.into(),
            icon: None,
            order_no: 1,
            status: 1,
            hide_menu: false,
            hide_breadcrumb: false,
            hide_children_in_menu: false,
            affix: false,
            frame_src: None,
            permission_code: None,
        })
        .await
        .unwrap()
        .id
    }

    let repo = Arc::new(DieselMenuRepository::new(pg_pool()));
    let tenant = Uuid::now_v7();
    let admin = add_menu(&repo, None, 0, "/admin").await;
    let operations = add_menu(&repo, None, admin, "operations").await;
    let feed = add_menu(&repo, None, admin, " //admin//feed/ ").await;
    let retired_ids = [
        feed,
        add_menu(&repo, Some(tenant), feed, "posts").await,
        add_menu(&repo, Some(tenant), feed, "/tenant/feed-alias").await,
        add_menu(&repo, None, admin, "/admin/matchmaking/templates").await,
        add_menu(&repo, None, 0, "/system/billing").await,
        add_menu(&repo, None, admin, "assistant").await,
        add_menu(&repo, None, admin, "bots").await,
        add_menu(&repo, None, admin, "stickers").await,
        add_menu(&repo, None, admin, "channels").await,
        add_menu(&repo, Some(tenant), admin, "forum/topics").await,
        add_menu(&repo, None, operations, "diagnostics/stickers").await,
    ];
    let tenant_page = add_menu(&repo, Some(tenant), admin, "feed-insights").await;
    let service = MenuService::new(repo.clone());

    for scope in [None, Some(tenant)] {
        let menus = service.get_all_menus(scope).await.unwrap();
        let ids: Vec<_> = menus.iter().map(|menu| menu.id).collect();
        assert!(ids.contains(&admin));
        assert!(ids.contains(&operations));
        assert_eq!(ids.contains(&tenant_page), scope.is_some());
        for id in retired_ids {
            assert!(!ids.contains(&id), "retired console menu {id} was returned");
        }
    }
    assert!(repo.find_by_id(feed).await.unwrap().is_some());
}

#[test]
fn postgres_menu_repository_real_diesel_path_emits_slow_query_log() {
    let previous_threshold = std::env::var("MENU_REPOSITORY_SLOW_QUERY_MS").ok();
    std::env::set_var("MENU_REPOSITORY_SLOW_QUERY_MS", "1");

    let tenant_id =
        Uuid::parse_str("018fd2ea-1b4c-7c11-8b77-00000000ee01").expect("tenant id should be valid");
    let captured = CapturedLogs::default();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(captured.clone())
        .finish();

    let result = tracing::subscriber::with_default(subscriber, || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("build menu repository test runtime");
        let pool = pg_pool();
        let held_connection = pool.get().expect("hold postgres connection");
        let release_handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            drop(held_connection);
        });

        let repo = DieselMenuRepository::new(pool);
        let result = runtime.block_on(repo.create(NewMenuEntity {
            tenant_id: Some(tenant_id),
            parent_id: 7,
            path: "/commercial-launch/menu".to_string(),
            name: "CommercialLaunchMenu".to_string(),
            component: Some("/commercial/menu/index".to_string()),
            redirect: Some("/commercial/menu/overview".to_string()),
            title: "Commercial Launch Menu".to_string(),
            icon: Some("ion:rocket-outline".to_string()),
            order_no: 42,
            status: 1,
            hide_menu: false,
            hide_breadcrumb: true,
            hide_children_in_menu: false,
            affix: true,
            frame_src: Some("https://console.example.test/commercial/menu".to_string()),
            permission_code: Some("commercial:menu:view".to_string()),
        }));
        release_handle
            .join()
            .expect("release postgres connection holder");
        result
    });

    match previous_threshold {
        Some(value) => std::env::set_var("MENU_REPOSITORY_SLOW_QUERY_MS", value),
        None => std::env::remove_var("MENU_REPOSITORY_SLOW_QUERY_MS"),
    }

    let menu = result.expect("postgres diesel menu create should succeed");
    assert_eq!(menu.tenant_id, Some(tenant_id));
    assert_eq!(menu.parent_id, 7);
    assert_eq!(menu.path, "/commercial-launch/menu");
    assert_eq!(menu.name, "CommercialLaunchMenu");
    assert_eq!(menu.component.as_deref(), Some("/commercial/menu/index"));
    assert_eq!(menu.redirect.as_deref(), Some("/commercial/menu/overview"));
    assert_eq!(menu.title, "Commercial Launch Menu");
    assert_eq!(menu.icon.as_deref(), Some("ion:rocket-outline"));
    assert_eq!(menu.order_no, 42);
    assert_eq!(menu.status, 1);
    assert!(!menu.hide_menu);
    assert!(menu.hide_breadcrumb);
    assert!(!menu.hide_children_in_menu);
    assert!(menu.affix);
    assert_eq!(
        menu.frame_src.as_deref(),
        Some("https://console.example.test/commercial/menu")
    );
    assert_eq!(
        menu.permission_code.as_deref(),
        Some("commercial:menu:view")
    );

    let output = captured.text();
    assert!(
        output.contains("\"target\":\"repository_slow_query\""),
        "postgres diesel menu repository must emit to shared slow-query target: {output}"
    );
    assert!(output.contains("\"message\":\"repository slow query\""));
    assert!(output.contains("\"backend\":\"diesel\""));
    assert!(output.contains("\"repository\":\"menu\""));
    assert!(output.contains("\"op_name\":\"menu_repository.diesel.create\""));
    assert!(output.contains("\"threshold_ms\":1"));
    assert!(
        !output.contains("018fd2ea-1b4c-7c11-8b77-00000000ee01")
            && !output.contains("CommercialLaunchMenu")
            && !output.contains("/commercial-launch/menu")
            && !output.contains("/commercial/menu/index")
            && !output.contains("/commercial/menu/overview")
            && !output.contains("Commercial Launch Menu")
            && !output.contains("ion:rocket-outline")
            && !output.contains("https://console.example.test/commercial/menu")
            && !output.contains("commercial:menu:view")
            && !output.contains("INSERT")
            && !output.contains("routers")
            && !output.contains("tenant_id")
            && !output.contains("parent_id")
            && !output.contains("path")
            && !output.contains("component")
            && !output.contains("permission_code"),
        "postgres diesel menu slow-query logs must stay sanitized: {output}"
    );
}
