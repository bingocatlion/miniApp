use actix_web::{test, web, App};
use std::sync::Arc;

use mp_server::middleware::HttpObservabilityMiddleware;
use mp_server::monitoring::SystemMetrics;
#[cfg(feature = "im")]
use mp_server::p2p::call::P2pCallCleanupStats;
#[cfg(feature = "im")]
use mp_server::updates::push::ExternalPushRetryWorkerReport;

#[actix_web::test]
async fn metrics_endpoint_returns_prometheus_text() {
    let metrics = SystemMetrics::default();
    metrics.connection_established();
    metrics.message_sent();
    mp_server::worker::metrics::set_outbox_pending("search", 42);

    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(metrics))
            .configure(mp_server::monitoring::configure),
    )
    .await;

    let request = test::TestRequest::get().uri("/metrics").to_request();
    let response = test::call_service(&app, request).await;
    assert!(response.status().is_success());

    let body = test::read_body(response).await;
    let text = std::str::from_utf8(&body).expect("utf8");
    assert!(text.contains("# HELP active_connections"));
    assert!(text.contains("messages_sent_total"));
    assert!(text.contains("mp_outbox_pending{domain=\"search\"} 42"));
}

/// With the optional `p2p` feature off (default) no P2P metric family is exported.
#[cfg(not(feature = "im"))]
#[actix_web::test]
async fn metrics_endpoint_omits_p2p_metrics_when_feature_disabled() {
    let metrics = SystemMetrics::default();
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(metrics))
            .configure(mp_server::monitoring::configure),
    )
    .await;

    let request = test::TestRequest::get().uri("/metrics").to_request();
    let response = test::call_service(&app, request).await;
    assert!(response.status().is_success());

    let body = test::read_body(response).await;
    let text = std::str::from_utf8(&body).expect("utf8");
    assert!(text.contains("messages_sent_total"));
    assert!(!text.contains("p2p_"));
}

#[cfg(feature = "im")]
#[actix_web::test]
async fn metrics_endpoint_exports_p2p_call_cleanup_stats() {
    let metrics = SystemMetrics::default();
    metrics.set_p2p_call_cleanup_stats(&P2pCallCleanupStats {
        run_count: 3,
        error_count: 1,
        last_run_at_ms: Some(1_700_000_123_000),
        last_removed_count: 8,
        last_error: Some("storage timeout".to_string()),
    });

    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(metrics))
            .configure(mp_server::monitoring::configure),
    )
    .await;

    let request = test::TestRequest::get().uri("/metrics").to_request();
    let response = test::call_service(&app, request).await;
    assert!(response.status().is_success());

    let body = test::read_body(response).await;
    let text = std::str::from_utf8(&body).expect("utf8");
    assert!(text.contains("# TYPE p2p_call_cleanup_runs_total counter"));
    assert!(text.contains("p2p_call_cleanup_runs_total 3"));
    assert!(text.contains("p2p_call_cleanup_errors_total 1"));
    assert!(text.contains("p2p_call_cleanup_last_run_timestamp_ms 1700000123000"));
    assert!(text.contains("p2p_call_cleanup_last_removed_count 8"));
    assert!(!text.contains("storage timeout"));
}

#[actix_web::test]
async fn metrics_endpoint_exports_http_observability_metrics() {
    let metrics = Arc::new(SystemMetrics::default());
    let metrics_data = web::Data::from(metrics.clone());

    let app = test::init_service(
        App::new()
            .wrap(HttpObservabilityMiddleware::new(metrics.clone()))
            .app_data(metrics_data.clone())
            .route("/api/v1/ping/{id}", web::get().to(|| async { "pong" }))
            .configure(mp_server::monitoring::configure),
    )
    .await;

    let observed_request = test::TestRequest::get()
        .uri("/api/v1/ping/12345678?token=secret")
        .to_request();
    let observed_response = test::call_service(&app, observed_request).await;
    assert!(observed_response.status().is_success());

    let metrics_request = test::TestRequest::get().uri("/metrics").to_request();
    let metrics_response = test::call_service(&app, metrics_request).await;
    assert!(metrics_response.status().is_success());

    let body = test::read_body(metrics_response).await;
    let text = std::str::from_utf8(&body).expect("utf8");
    assert!(text.contains("# TYPE backend_http_requests_total counter"));
    assert!(text.contains(
        "backend_http_requests_total{method=\"GET\",route=\"/api/v1/ping/{id}\",status=\"200\"} 1"
    ));
    assert!(text.contains("backend_http_request_duration_seconds_bucket"));
    assert!(text.contains("backend_http_request_duration_seconds_count"));
    assert!(text.contains("backend_http_in_flight_requests{route=\"/api/v1/ping/{id}\"} 0"));
    assert!(text.contains("backend_http_rate_limit_hits_total{route=\"/api/v1/ping/{id}\"} 1"));
    assert!(!text.contains("token=secret"));
    assert!(!text.contains("?token"));
    assert!(!text.contains("12345678"));
}

#[cfg(feature = "im")]
#[actix_web::test]
async fn metrics_endpoint_exports_websocket_observability_metrics() {
    let metrics = SystemMetrics::default();
    metrics.record_ws_connection_open("authenticated", "ok");
    metrics.record_ws_frame("in", "text", 13);
    metrics.record_ws_frame("out", "binary", 8);
    metrics.record_ws_send_error("transport timeout with user_id=42");
    metrics.record_ws_auth_failure("Bearer secret-token");
    metrics.record_ws_connection_close("normal close with message_id=abc");

    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(metrics))
            .configure(mp_server::monitoring::configure),
    )
    .await;

    let request = test::TestRequest::get().uri("/metrics").to_request();
    let response = test::call_service(&app, request).await;
    assert!(response.status().is_success());

    let body = test::read_body(response).await;
    let text = std::str::from_utf8(&body).expect("utf8");
    assert!(text.contains("# TYPE backend_ws_connections gauge"));
    assert!(text.contains("backend_ws_connections{auth_state=\"authenticated\"} 0"));
    assert!(text.contains(
        "backend_ws_connection_open_total{auth_state=\"authenticated\",result=\"ok\"} 1"
    ));
    assert!(text.contains("backend_ws_connection_close_total{reason=\"normal\"} 1"));
    assert!(text.contains("backend_ws_frames_total{direction=\"in\",frame_type=\"text\"} 1"));
    assert!(
        text.contains("backend_ws_frame_bytes_total{direction=\"out\",frame_type=\"binary\"} 8")
    );
    assert!(text.contains("backend_ws_send_errors_total{error_class=\"transport_error\"} 1"));
    assert!(text.contains("backend_ws_auth_failures_total{reason=\"auth_failed\"} 1"));
    assert!(!text.contains("secret-token"));
    assert!(!text.contains("user_id"));
    assert!(!text.contains("message_id"));
}

#[cfg(feature = "im")]
#[actix_web::test]
async fn metrics_endpoint_exports_rpc_observability_metrics() {
    let metrics = SystemMetrics::default();
    metrics.rpc_request_started("messages.sendMessage", 1001);
    metrics.rpc_request_finished("messages.sendMessage", 1001, "ok", "none", 21_000, 64, 128);
    metrics.record_rpc_decode_error("messages.sendMessage", 1001, "invalid secret-token payload");
    metrics.record_rpc_auth_failure("auth.importLoginToken", 2001, "Bearer secret-token");

    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(metrics))
            .configure(mp_server::monitoring::configure),
    )
    .await;

    let request = test::TestRequest::get().uri("/metrics").to_request();
    let response = test::call_service(&app, request).await;
    assert!(response.status().is_success());

    let body = test::read_body(response).await;
    let text = std::str::from_utf8(&body).expect("utf8");
    assert!(text.contains("# TYPE backend_rpc_requests_total counter"));
    assert!(text.contains("backend_rpc_requests_total{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\",status=\"ok\",error_class=\"none\"} 1"));
    assert!(text.contains("backend_rpc_request_duration_seconds_count{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\",status=\"ok\",error_class=\"none\"} 1"));
    assert!(text.contains("backend_rpc_decode_errors_total{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\",error_class=\"rpc_error\"} 1"));
    assert!(text.contains("backend_rpc_auth_failures_total{rpc_method=\"auth.importLoginToken\",rpc_method_id=\"2001\",reason=\"auth_failed\"} 1"));
    assert!(text.contains("backend_rpc_payload_bytes_total{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\",direction=\"request\"} 64"));
    assert!(text.contains("backend_rpc_payload_bytes_total{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\",direction=\"response\"} 128"));
    assert!(text.contains(
        "backend_rpc_in_flight{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\"} 0"
    ));
    assert!(!text.contains("secret-token"));
    assert!(!text.contains("user_id"));
    assert!(!text.contains("message_id"));
}

#[cfg(feature = "im")]
#[actix_web::test]
async fn metrics_endpoint_exports_im_observability_metrics() {
    let metrics = SystemMetrics::default();
    metrics.message_sent();
    metrics.message_delivered();
    metrics.delivery_error();
    metrics.record_im_delivery_duration_us("private", "websocket", 25_000);
    metrics.set_im_offline_queue_size("offline", 7);
    metrics.set_im_ordering_pending_messages(3);
    metrics.record_im_duplicate_message_dropped("group");
    metrics.record_im_permission_denial("messages.sendMessage");
    metrics.record_im_dialog_operation("pin", "ok");
    metrics.record_im_group_operation("invite", "denied");
    metrics.record_im_channel_operation("publish", "ok");
    metrics.record_im_participant_lookup_duration_us("group", "ok", 15_000);
    metrics.record_im_fanout("channel", "ok", 128, 30_000);

    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(metrics))
            .configure(mp_server::monitoring::configure),
    )
    .await;

    let request = test::TestRequest::get().uri("/metrics").to_request();
    let response = test::call_service(&app, request).await;
    assert!(response.status().is_success());

    let body = test::read_body(response).await;
    let text = std::str::from_utf8(&body).expect("utf8");
    assert!(text.contains("# TYPE backend_im_messages_sent_total counter"));
    assert!(text
        .contains("backend_im_messages_sent_total{chat_type=\"unknown\",encrypted=\"unknown\"} 1"));
    assert!(text.contains("backend_im_messages_delivered_total{delivery_stage=\"websocket\"} 1"));
    assert!(text.contains("backend_im_messages_failed_total{error_class=\"delivery_error\",delivery_stage=\"unknown\"} 1"));
    assert!(text.contains("backend_im_message_delivery_duration_seconds_count{chat_type=\"private\",delivery_stage=\"websocket\"} 1"));
    assert!(text.contains("backend_im_message_delivery_duration_seconds_sum{chat_type=\"private\",delivery_stage=\"websocket\"} 0.025000"));
    assert!(text.contains("backend_im_offline_queue_size{queue=\"offline\"} 7"));
    assert!(text.contains("backend_im_ordering_pending_messages 3"));
    assert!(text.contains("backend_im_duplicate_messages_dropped_total{chat_type=\"group\"} 1"));
    assert!(
        text.contains("backend_im_permission_denials_total{operation=\"messages.sendMessage\"} 1")
    );
    assert!(text.contains("backend_im_dialog_operations_total{operation=\"pin\",status=\"ok\"} 1"));
    assert!(text
        .contains("backend_im_group_operations_total{operation=\"invite\",status=\"denied\"} 1"));
    assert!(
        text.contains("backend_im_channel_operations_total{operation=\"publish\",status=\"ok\"} 1")
    );
    assert!(text.contains(
        "backend_im_participant_lookup_duration_seconds_count{chat_type=\"group\",status=\"ok\"} 1"
    ));
    assert!(text.contains(
        "backend_im_participant_lookup_duration_seconds_sum{chat_type=\"group\",status=\"ok\"} 0.015000"
    ));
    assert!(text.contains("backend_im_fanout_recipients{chat_type=\"channel\",status=\"ok\"} 128"));
    assert!(text.contains(
        "backend_im_fanout_duration_seconds_count{chat_type=\"channel\",status=\"ok\"} 1"
    ));
    assert!(text.contains(
        "backend_im_fanout_duration_seconds_sum{chat_type=\"channel\",status=\"ok\"} 0.030000"
    ));
    assert!(!text.contains("user_id"));
    assert!(!text.contains("message_id"));
    assert!(!text.contains("chat_id"));
    assert!(!text.contains("channel_id"));
    assert!(!text.contains("group_id"));
}

#[actix_web::test]
async fn metrics_endpoint_exports_file_observability_metrics() {
    let metrics = SystemMetrics::default();
    metrics.record_file_operation("upload", "ok", 42_000);
    metrics.record_file_operation("download", "error", 84_000);
    metrics.record_file_bytes("upload", 2048);
    metrics.record_file_bytes("download", 1024);
    metrics.record_file_multipart_part("upload", "ok");
    metrics.record_file_multipart_inflight("upload", 2);
    metrics.record_file_instant_upload("hit");
    metrics.record_file_encrypted("upload", "encrypted");

    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(metrics))
            .configure(mp_server::monitoring::configure),
    )
    .await;

    let request = test::TestRequest::get().uri("/metrics").to_request();
    let response = test::call_service(&app, request).await;
    assert!(response.status().is_success());

    let body = test::read_body(response).await;
    let text = std::str::from_utf8(&body).expect("utf8");
    assert!(text.contains("# TYPE backend_file_operations_total counter"));
    assert!(text.contains("backend_file_operations_total{operation=\"upload\",status=\"ok\"} 1"));
    assert!(
        text.contains("backend_file_operations_total{operation=\"download\",status=\"error\"} 1")
    );
    assert!(text.contains(
        "backend_file_operation_duration_seconds_count{operation=\"upload\",status=\"ok\"} 1"
    ));
    assert!(text.contains(
        "backend_file_operation_duration_seconds_sum{operation=\"download\",status=\"error\"} 0.084000"
    ));
    assert!(text.contains("backend_file_bytes_total{direction=\"upload\"} 2048"));
    assert!(text.contains("backend_file_bytes_total{direction=\"download\"} 1024"));
    assert!(
        text.contains("backend_file_multipart_parts_total{operation=\"upload\",status=\"ok\"} 1")
    );
    assert!(text.contains("backend_file_multipart_inflight{operation=\"upload\"} 2"));
    assert!(text.contains("backend_file_instant_upload_total{result=\"hit\"} 1"));
    assert!(
        text.contains("backend_file_encrypted_total{operation=\"upload\",encrypted=\"true\"} 1")
    );
    assert!(!text.contains("filename"));
    assert!(!text.contains("file_id"));
    assert!(!text.contains("storage_path"));
}

#[cfg(feature = "im")]
#[actix_web::test]
async fn metrics_endpoint_exports_e2ee_observability_metrics() {
    let metrics = SystemMetrics::default();
    metrics.record_e2ee_secret_chat_session("created", "ok");
    metrics.record_e2ee_encrypted_message("private", "sent");
    metrics.set_e2ee_session_state("active", 2);
    metrics.record_e2ee_member_check_failure("not_member");
    metrics.record_e2ee_target_offline("private");

    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(metrics))
            .configure(mp_server::monitoring::configure),
    )
    .await;

    let request = test::TestRequest::get().uri("/metrics").to_request();
    let response = test::call_service(&app, request).await;
    assert!(response.status().is_success());

    let body = test::read_body(response).await;
    let text = std::str::from_utf8(&body).expect("utf8");
    assert!(text.contains("# TYPE backend_e2ee_secret_chat_sessions_total counter"));
    assert!(text.contains(
        "backend_e2ee_secret_chat_sessions_total{operation=\"created\",status=\"ok\"} 1"
    ));
    assert!(text.contains(
        "backend_e2ee_encrypted_messages_total{chat_type=\"private\",direction=\"sent\"} 1"
    ));
    assert!(text.contains("backend_e2ee_session_state{state=\"active\"} 2"));
    assert!(text.contains("backend_e2ee_member_check_failures_total{reason=\"not_member\"} 1"));
    assert!(text.contains("backend_e2ee_target_offline_total{chat_type=\"private\"} 1"));
    assert!(!text.contains("g_a"));
    assert!(!text.contains("g_b"));
    assert!(!text.contains("fingerprint"));
    assert!(!text.contains("key_id"));
}

#[cfg(feature = "im")]
#[actix_web::test]
async fn metrics_endpoint_exports_business_slo_input_series() {
    let metrics = SystemMetrics::default();
    metrics.rpc_request_started("messages.sendMessage", 1001);
    metrics.rpc_request_finished("messages.sendMessage", 1001, "ok", "none", 25_000, 64, 128);
    metrics.message_delivered();
    metrics.delivery_error();
    metrics.record_updates_get_difference_latency_ms(84);
    metrics.record_file_operation("upload", "ok", 42_000);
    metrics.record_file_operation("multipart_upload", "error", 64_000);
    metrics.record_updates_external_push_retry_report(ExternalPushRetryWorkerReport {
        due: 3,
        retrying: 3,
        succeeded: 1,
        rescheduled: 1,
        terminal: 1,
        missing_token: 1,
        missing_provider: 0,
    });

    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(metrics))
            .configure(mp_server::monitoring::configure),
    )
    .await;

    let request = test::TestRequest::get().uri("/metrics").to_request();
    let response = test::call_service(&app, request).await;
    assert!(response.status().is_success());

    let body = test::read_body(response).await;
    let text = std::str::from_utf8(&body).expect("utf8");
    assert!(text.contains("backend_rpc_request_duration_seconds_bucket"));
    assert!(text.contains("backend_rpc_request_duration_seconds_count{rpc_method=\"messages.sendMessage\",rpc_method_id=\"1001\",status=\"ok\",error_class=\"none\"} 1"));
    assert!(text.contains("backend_im_messages_delivered_total{delivery_stage=\"websocket\"} 1"));
    assert!(text.contains("backend_im_messages_failed_total{error_class=\"delivery_error\",delivery_stage=\"unknown\"} 1"));
    assert!(text.contains("backend_updates_get_difference_duration_seconds_bucket{le=\"0.1\"} 1"));
    assert!(text.contains("backend_updates_get_difference_duration_seconds_count 1"));
    assert!(text.contains("backend_file_operations_total{operation=\"upload\",status=\"ok\"} 1"));
    assert!(text.contains(
        "backend_file_operations_total{operation=\"multipart_upload\",status=\"error\"} 1"
    ));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"terminal\"} 1"));
    assert!(text.contains("backend_updates_external_push_retry_total{result=\"succeeded\"} 1"));
}
