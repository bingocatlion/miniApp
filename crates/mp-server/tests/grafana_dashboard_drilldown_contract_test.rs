use serde_json::Value;

fn dashboard(path: &str) -> Value {
    let full_path = format!("{}/{}", env!("CARGO_MANIFEST_DIR"), path);
    let raw = std::fs::read_to_string(&full_path)
        .unwrap_or_else(|err| panic!("read dashboard {full_path}: {err}"));
    serde_json::from_str(&raw).unwrap_or_else(|err| panic!("parse dashboard {full_path}: {err}"))
}

fn dashboard_link_url<'a>(dashboard: &'a Value, title: &str) -> &'a str {
    dashboard["links"]
        .as_array()
        .expect("dashboard links should be an array")
        .iter()
        .find(|link| link["title"].as_str() == Some(title))
        .and_then(|link| link["url"].as_str())
        .unwrap_or_else(|| panic!("dashboard link {title} should exist"))
}

fn panel_link_url<'a>(dashboard: &'a Value, panel_title: &str, link_title: &str) -> &'a str {
    dashboard["panels"]
        .as_array()
        .expect("dashboard panels should be an array")
        .iter()
        .find(|panel| panel["title"].as_str() == Some(panel_title))
        .and_then(|panel| panel["fieldConfig"]["defaults"]["links"].as_array())
        .and_then(|links| {
            links
                .iter()
                .find(|link| link["title"].as_str() == Some(link_title))
        })
        .and_then(|link| link["url"].as_str())
        .unwrap_or_else(|| panic!("panel link {panel_title} / {link_title} should exist"))
}

fn assert_tempo_explore_link(url: &str, required_terms: &[&str]) {
    assert!(
        url.starts_with("/explore?"),
        "link should open Grafana Explore: {url}"
    );
    assert!(
        url.contains("schemaVersion=1"),
        "link should use Explore panes schema: {url}"
    );
    assert!(
        url.contains("%22datasource%22:%22tempo%22"),
        "link should target Tempo: {url}"
    );
    assert!(
        url.contains("%22from%22:%22now-24h%22"),
        "link should retain enough history for acceptance and incident drilldown: {url}"
    );
    for term in required_terms {
        assert!(url.contains(term), "link should contain {term}: {url}");
    }
}

fn assert_no_ephemeral_service_name(url: &str) {
    assert!(
        !url.contains("mp-server-live-"),
        "drilldown must not be pinned to an acceptance-only service instance: {url}"
    );
}

#[test]
fn files_push_dashboard_exposes_file_and_push_trace_drilldowns() {
    let dashboard = dashboard("config/grafana/dashboards/backend-files-push.json");

    let file_failure_url = dashboard_link_url(&dashboard, "File failure traces");
    assert_tempo_explore_link(file_failure_url, &["file.download", "mp-platform"]);
    assert_no_ephemeral_service_name(file_failure_url);
    let push_terminal_url = dashboard_link_url(&dashboard, "Push terminal failure traces");
    assert_tempo_explore_link(
        push_terminal_url,
        &[
            "push.terminal_failure",
            "push_terminal_failure",
            "mp-platform",
        ],
    );
    assert_no_ephemeral_service_name(push_terminal_url);
    let file_panel_url = panel_link_url(&dashboard, "File Operations", "Open file.download traces");
    assert_tempo_explore_link(file_panel_url, &["file.download", "mp-platform"]);
    assert_no_ephemeral_service_name(file_panel_url);
}

#[test]
fn im_core_dashboard_exposes_updates_and_historical_secret_chat_trace_drilldowns() {
    let dashboard = dashboard("config/grafana/dashboards/backend-im-core.json");

    let updates_url = dashboard_link_url(&dashboard, "Updates getChannelDifference traces");
    assert_tempo_explore_link(updates_url, &["handle", "mp-platform"]);
    assert_no_ephemeral_service_name(updates_url);
    let e2ee_url = dashboard_link_url(&dashboard, "Historical secret chat traces");
    assert_tempo_explore_link(e2ee_url, &["backend.e2ee.secret_chat", "mp-platform"]);
    assert_no_ephemeral_service_name(e2ee_url);
    let updates_panel_url = panel_link_url(
        &dashboard,
        "Updates Backlog",
        "Open updates.getChannelDifference traces",
    );
    assert_tempo_explore_link(updates_panel_url, &["handle", "mp-platform"]);
    assert_no_ephemeral_service_name(updates_panel_url);
}

#[test]
fn rpc_dashboard_exposes_send_message_trace_drilldown() {
    let dashboard = dashboard("config/grafana/dashboards/backend-rpc.json");
    let rpc_url = dashboard_link_url(&dashboard, "messages.sendMessage traces");
    assert_tempo_explore_link(rpc_url, &["rpc%20messages.sendMessage", "mp-platform"]);
    assert_no_ephemeral_service_name(rpc_url);
}
