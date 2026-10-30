/// GET /api/v1/admin/audits
#[get("/api/v1/admin/audits")]
pub async fn list_admin_audits(
    req: HttpRequest,
    query: web::Query<AdminAuditQuery>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
    #[cfg(feature = "diesel-backend")] db_pool: Option<
        web::Data<DbPool>,
    >,
) -> HttpResponse {
    let locale = get_locale(&req);
    let pagination = normalize_pagination(query.page, query.page_size);
    let audit_query = AuditLogQuery {
        tenant_id: Some(user.tenant_id),
        user_id: query.user_id,
        action: query.action,
        resource_type: query.resource_type.clone(),
        resource_id: query.resource_id.clone(),
        success: query.success,
        start_time: query.start_time,
        end_time: query.end_time,
        page: Some(pagination.page),
        page_size: Some(pagination.page_size),
        ..Default::default()
    };

    #[cfg(feature = "diesel-backend")]
    {
        if let Some(pool) = db_pool {
            let logger = DatabaseAuditLogger::new(pool.get_ref().clone());
            let list = match logger.query(&audit_query).await {
                Ok(items) => items,
                Err(err) => {
                    return ErrorResponse::new(ErrorCode::General, i18n.error(&locale, "general"))
                        .with_details(json!({ "detail": err.to_string() }))
                        .to_response(StatusCode::INTERNAL_SERVER_ERROR);
                }
            };

            let total = match logger
                .count(&AuditLogQuery {
                    page: None,
                    page_size: None,
                    ..audit_query
                })
                .await
            {
                Ok(value) => value as i64,
                Err(err) => {
                    return ErrorResponse::new(ErrorCode::General, i18n.error(&locale, "general"))
                        .with_details(json!({ "detail": err.to_string() }))
                        .to_response(StatusCode::INTERNAL_SERVER_ERROR);
                }
            };

            return HttpResponse::Ok().json(PagedResponse::new(
                "success".to_string(),
                list,
                pagination.page as i32,
                pagination.page_size as i32,
                total,
            ));
        }
    }

    if let Some(manager) = audit_manager {
        let list = match manager.query(&audit_query).await {
            Ok(items) => items,
            Err(err) => {
                return ErrorResponse::new(ErrorCode::General, i18n.error(&locale, "general"))
                    .with_details(json!({ "detail": err.to_string() }))
                    .to_response(StatusCode::SERVICE_UNAVAILABLE);
            }
        };

        let total = match manager
            .count(&AuditLogQuery {
                page: None,
                page_size: None,
                ..audit_query
            })
            .await
        {
            Ok(value) => value as i64,
            Err(err) => {
                return ErrorResponse::new(ErrorCode::General, i18n.error(&locale, "general"))
                    .with_details(json!({ "detail": err.to_string() }))
                    .to_response(StatusCode::SERVICE_UNAVAILABLE);
            }
        };

        return HttpResponse::Ok().json(PagedResponse::new(
            "success".to_string(),
            list,
            pagination.page as i32,
            pagination.page_size as i32,
            total,
        ));
    }

    analytics_configuration_error_response(&i18n, &locale, "audit logger is not enabled")
}

#[cfg(feature = "im")]
/// GET /api/v1/admin/tenants/apps
#[get("/api/v1/admin/tenants/apps")]
pub async fn list_admin_tenant_app_mappings(
    req: HttpRequest,
    query: web::Query<AdminTenantAppMappingQuery>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let pagination = normalize_pagination(query.page, query.page_size);
    let is_system_admin = user.tenant_id == uuid::Uuid::nil();
    let filter = TenantAppMappingFilter {
        tenant_id: if is_system_admin {
            query.tenant_id
        } else {
            Some(user.tenant_id)
        },
        app_id: query.app_id,
        search: normalize_optional_text(query.q.clone()),
    };
    let repository = messaging_service
        .repository_manager()
        .database_manager()
        .tenant_app_mapping_repository();

    match repository.list(filter, pagination.clone()).await {
        Ok(page_result) => HttpResponse::Ok().json(PagedResponse::new(
            "success".to_string(),
            page_result
                .items
                .into_iter()
                .map(admin_tenant_app_mapping_from_entity)
                .collect::<Vec<_>>(),
            page_result.page as i32,
            page_result.page_size as i32,
            page_result.total,
        )),
        Err(err) => analytics_configuration_error_response(&i18n, &locale, &err.to_string()),
    }
}

#[cfg(feature = "im")]
/// POST /api/v1/admin/tenants/apps
#[post("/api/v1/admin/tenants/apps")]
pub async fn upsert_admin_tenant_app_mapping(
    req: HttpRequest,
    body: web::Json<AdminTenantAppMappingBody>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    if user.tenant_id != uuid::Uuid::nil() {
        return ErrorResponse::new(
            ErrorCode::PermissionDenied,
            i18n.error(&locale, ErrorCode::PermissionDenied.i18n_key()),
        )
        .to_response(StatusCode::FORBIDDEN);
    }

    let payload = body.into_inner();
    if !valid_tenant_app_mapping_identity(payload.tenant_id, payload.app_id) {
        return ErrorResponse::new(
            ErrorCode::InvalidParams,
            i18n.error(&locale, ErrorCode::InvalidParams.i18n_key()),
        )
        .with_details(json!({ "detail": "tenant_id and non-zero app_id are required" }))
        .to_response(ErrorCode::InvalidParams.http_status());
    }
    let label = payload.label.and_then(|value| {
        let trimmed = value.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    });

    let repository = messaging_service
        .repository_manager()
        .database_manager()
        .tenant_app_mapping_repository();

    match repository
        .upsert(payload.tenant_id, payload.app_id, label)
        .await
    {
        Ok(()) => HttpResponse::Ok().json(SuccessResponse::<()>::ok("success".to_string())),
        Err(err) => analytics_configuration_error_response(&i18n, &locale, &err.to_string()),
    }
}

#[cfg(feature = "im")]
/// DELETE /api/v1/admin/tenants/apps/{app_id}
#[delete("/api/v1/admin/tenants/apps/{app_id}")]
pub async fn delete_admin_tenant_app_mapping(
    req: HttpRequest,
    path: web::Path<i64>,
    query: web::Query<AdminTenantAppMappingDeleteQuery>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    if user.tenant_id != uuid::Uuid::nil() {
        return ErrorResponse::new(
            ErrorCode::PermissionDenied,
            i18n.error(&locale, ErrorCode::PermissionDenied.i18n_key()),
        )
        .to_response(StatusCode::FORBIDDEN);
    }
    let app_id = path.into_inner();
    let Some(tenant_id) = query.tenant_id else {
        return ErrorResponse::new(
            ErrorCode::InvalidParams,
            i18n.error(&locale, ErrorCode::InvalidParams.i18n_key()),
        )
        .with_details(json!({ "detail": "tenant_id is required" }))
        .to_response(ErrorCode::InvalidParams.http_status());
    };
    if !valid_tenant_app_mapping_identity(tenant_id, app_id) {
        return ErrorResponse::new(
            ErrorCode::InvalidParams,
            i18n.error(&locale, ErrorCode::InvalidParams.i18n_key()),
        )
        .with_details(json!({ "detail": "tenant_id and non-zero app_id are required" }))
        .to_response(ErrorCode::InvalidParams.http_status());
    }

    let repository = messaging_service
        .repository_manager()
        .database_manager()
        .tenant_app_mapping_repository();

    match repository.delete(tenant_id, app_id).await {
        Ok(affected) => HttpResponse::Ok().json(SuccessResponse::with_data(
            "success".to_string(),
            json!({ "deleted": affected }),
        )),
        Err(err) => analytics_configuration_error_response(&i18n, &locale, &err.to_string()),
    }
}

#[cfg(feature = "im")]
fn admin_tenant_app_mapping_from_entity(
    entity: TenantAppMappingEntity,
) -> AdminTenantAppMappingItem {
    AdminTenantAppMappingItem {
        tenant_id: entity.tenant_id,
        tenant_name: entity.tenant_name,
        tenant_domain: entity.tenant_domain,
        tenant_status: entity.tenant_status,
        app_id: entity.app_id,
        label: entity.label,
        created_at: entity.created_at,
        updated_at: entity.updated_at,
    }
}

#[cfg(feature = "im")]
fn valid_tenant_app_mapping_identity(tenant_id: uuid::Uuid, app_id: i64) -> bool {
    tenant_id != uuid::Uuid::nil() && app_id != 0
}

/// GET /api/v1/admin/audits/export
#[get("/api/v1/admin/audits/export")]
pub async fn export_admin_audits_csv(
    req: HttpRequest,
    query: web::Query<AdminAuditQuery>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
    #[cfg(feature = "diesel-backend")] db_pool: Option<
        web::Data<DbPool>,
    >,
) -> HttpResponse {
    let locale = get_locale(&req);
    let page = query.page.unwrap_or(1).max(1);
    let page_size = query.page_size.unwrap_or(2000).clamp(1, 5000);
    let audit_query = AuditLogQuery {
        tenant_id: Some(user.tenant_id),
        user_id: query.user_id,
        action: query.action,
        resource_type: query.resource_type.clone(),
        resource_id: query.resource_id.clone(),
        success: query.success,
        start_time: query.start_time,
        end_time: query.end_time,
        page: Some(page),
        page_size: Some(page_size),
        ..Default::default()
    };

    #[cfg(feature = "diesel-backend")]
    {
        if let Some(pool) = db_pool {
            let logger = DatabaseAuditLogger::new(pool.get_ref().clone());
            let items = match logger.query(&audit_query).await {
                Ok(items) => items,
                Err(err) => {
                    return ErrorResponse::new(ErrorCode::General, i18n.error(&locale, "general"))
                        .with_details(json!({ "detail": err.to_string() }))
                        .to_response(StatusCode::INTERNAL_SERVER_ERROR);
                }
            };
            let total = match logger
                .count(&AuditLogQuery {
                    page: None,
                    page_size: None,
                    ..audit_query
                })
                .await
            {
                Ok(value) => value as i64,
                Err(err) => {
                    return ErrorResponse::new(ErrorCode::General, i18n.error(&locale, "general"))
                        .with_details(json!({ "detail": err.to_string() }))
                        .to_response(StatusCode::INTERNAL_SERVER_ERROR);
                }
            };

            return audit_export_response(
                &req,
                audit_manager.as_ref(),
                &user,
                page,
                page_size,
                total,
                items,
            )
            .await;
        }
    }

    if let Some(manager) = audit_manager.as_ref() {
        let items = match manager.query(&audit_query).await {
            Ok(items) => items,
            Err(err) => {
                return ErrorResponse::new(ErrorCode::General, i18n.error(&locale, "general"))
                    .with_details(json!({ "detail": err.to_string() }))
                    .to_response(StatusCode::SERVICE_UNAVAILABLE);
            }
        };
        let total = match manager
            .count(&AuditLogQuery {
                page: None,
                page_size: None,
                ..audit_query
            })
            .await
        {
            Ok(value) => value as i64,
            Err(err) => {
                return ErrorResponse::new(ErrorCode::General, i18n.error(&locale, "general"))
                    .with_details(json!({ "detail": err.to_string() }))
                    .to_response(StatusCode::SERVICE_UNAVAILABLE);
            }
        };

        return audit_export_response(&req, Some(manager), &user, page, page_size, total, items)
            .await;
    }

    analytics_configuration_error_response(&i18n, &locale, "audit logger is not enabled")
}

async fn audit_export_response(
    req: &HttpRequest,
    audit_manager: Option<&web::Data<Arc<AuditLogManager>>>,
    user: &AuthenticatedUser,
    page: u32,
    page_size: u32,
    total: i64,
    items: Vec<AuditLog>,
) -> HttpResponse {
    let exported = items.len();
    let truncated = ((page.saturating_sub(1) as i64) * page_size as i64 + exported as i64) < total;
    let filename = format!(
        "admin_audits_{}_p{}_s{}.csv",
        Utc::now().format("%Y%m%d_%H%M%S"),
        page,
        page_size,
    );
    let content = build_admin_audits_csv(&items);

    if let Some(audit) = audit_manager {
        audit
            .log(
                AuditLog::new(
                    user.tenant_id,
                    user.user_id,
                    AuditAction::Export,
                    "audit_logs".to_string(),
                    None,
                )
                .with_success(true)
                .with_details(json!({
                    "path": req.path(),
                    "exported": exported,
                    "total": total,
                    "page": page,
                    "page_size": page_size,
                    "truncated": truncated,
                })),
            )
            .await;
    }

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        json!({
            "filename": filename,
            "content": content,
            "exported": exported,
            "truncated": truncated,
            "total": total,
            "page": page,
            "page_size": page_size,
        }),
    ))
}

fn build_admin_audits_csv(items: &[AuditLog]) -> String {
    let mut rows = Vec::with_capacity(items.len() + 1);
    rows.push(
        "id,tenant_id,platform_id,user_id,action,resource_type,resource_id,success,ip_address,user_agent,error_message,created_at,details"
            .to_string(),
    );
    for item in items {
        let row = [
            item.id.to_string(),
            item.tenant_id.to_string(),
            item.platform_id.clone().unwrap_or_default(),
            item.user_id.to_string(),
            item.action.as_str().to_string(),
            item.resource_type.clone(),
            item.resource_id.clone().unwrap_or_default(),
            item.success.to_string(),
            item.ip_address.clone().unwrap_or_default(),
            item.user_agent.clone().unwrap_or_default(),
            item.error_message.clone().unwrap_or_default(),
            item.created_at.to_rfc3339(),
            item.details
                .as_ref()
                .map(|value| value.to_string())
                .unwrap_or_default(),
        ]
        .into_iter()
        .map(|value| csv_escape_field(&value))
        .collect::<Vec<_>>()
        .join(",");
        rows.push(row);
    }
    rows.join("\n")
}

#[cfg(feature = "im")]
/// GET /api/v1/admin/metrics
#[get("/api/v1/admin/metrics")]
pub async fn get_admin_metrics(
    _req: HttpRequest,
    _i18n: web::Data<I18n>,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    system_metrics: Option<web::Data<Arc<SystemMetrics>>>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    let system_snapshot = system_metrics
        .as_ref()
        .map(|metrics| metrics.snapshot())
        .unwrap_or_else(|| crate::monitoring::SystemMetricsSnapshot {
            uptime_seconds: 0.0,
            active_connections: 0,
            messages_sent_total: 0,
            messages_delivered_total: 0,
            delivery_errors_total: 0,
            external_push_retry_due_total: 0,
            external_push_retry_claimed_total: 0,
            external_push_retry_succeeded_total: 0,
            external_push_retry_rescheduled_total: 0,
            external_push_retry_terminal_total: 0,
            external_push_retry_missing_token_total: 0,
            external_push_retry_missing_provider_total: 0,
        });
    let router_delivery = messaging_service.get_delivery_stats().await;
    let router_ordering = messaging_service.get_ordering_stats().await;
    let feed_compat_snapshot = FEED_COMPAT_METRICS_RUNTIME.snapshot();
    let sdk_diagnostics = json!({
        "available": true,
        "source": "backend_runtime_feed_compat",
        "updated_at_unix": feed_compat_snapshot.updated_at_unix,
        "feed_compat_send_calls": feed_compat_snapshot.feed_compat_send_calls,
        "feed_compat_forward_calls": feed_compat_snapshot.feed_compat_forward_calls,
        "feed_compat_total_calls": feed_compat_snapshot.feed_compat_total_calls
    });

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        json!({
            "system": system_snapshot,
            "router_delivery": router_delivery,
            "router_ordering": router_ordering,
            "sdk_diagnostics": sdk_diagnostics,
            "feed_compat_send_calls": feed_compat_snapshot.feed_compat_send_calls,
            "feed_compat_forward_calls": feed_compat_snapshot.feed_compat_forward_calls,
            "feed_compat_total_calls": feed_compat_snapshot.feed_compat_total_calls,
            "queue_total": messaging_service.get_total_queue_size().await,
            "pending_ordering_total": messaging_service.get_total_pending_ordering_count().await
        }),
    ))
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize, Default)]
pub struct AdminFeedCompatMetricsReportBody {
    /// `absolute`（默认）或 `delta`
    pub mode: Option<String>,
    pub feed_compat_send_calls: Option<u64>,
    pub feed_compat_forward_calls: Option<u64>,
}

#[cfg(feature = "im")]
/// POST /api/v1/admin/metrics/feed-compat/report
#[post("/api/v1/admin/metrics/feed-compat/report")]
pub async fn report_admin_feed_compat_metrics(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    body: web::Json<AdminFeedCompatMetricsReportBody>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    if body.feed_compat_send_calls.is_none() && body.feed_compat_forward_calls.is_none() {
        return ErrorResponse::new(
            ErrorCode::InvalidParams,
            i18n.error(&get_locale(&req), "invalid_params"),
        )
        .with_details(json!({
            "detail": "at least one of feed_compat_send_calls/feed_compat_forward_calls is required"
        }))
        .to_response(StatusCode::BAD_REQUEST);
    }

    let current = FEED_COMPAT_METRICS_RUNTIME.snapshot();
    let mode = body
        .mode
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("absolute");

    let updated = match mode {
        "absolute" => FEED_COMPAT_METRICS_RUNTIME.set_absolute(
            body.feed_compat_send_calls
                .unwrap_or(current.feed_compat_send_calls),
            body.feed_compat_forward_calls
                .unwrap_or(current.feed_compat_forward_calls),
        ),
        "delta" => FEED_COMPAT_METRICS_RUNTIME.add_delta(
            body.feed_compat_send_calls.unwrap_or(0),
            body.feed_compat_forward_calls.unwrap_or(0),
        ),
        other => {
            return ErrorResponse::new(
                ErrorCode::InvalidParams,
                i18n.error(&get_locale(&req), "invalid_params"),
            )
            .with_details(json!({
                "detail": format!("unsupported mode: {other}, expected absolute or delta")
            }))
            .to_response(StatusCode::BAD_REQUEST);
        }
    };

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        json!({
            "performed": true,
            "mode": mode,
            "feed_compat_send_calls": updated.feed_compat_send_calls,
            "feed_compat_forward_calls": updated.feed_compat_forward_calls,
            "feed_compat_total_calls": updated.feed_compat_total_calls,
            "updated_at_unix": updated.updated_at_unix
        }),
    ))
}

#[cfg(feature = "im")]
/// POST /api/v1/admin/metrics/feed-compat/reset
#[post("/api/v1/admin/metrics/feed-compat/reset")]
pub async fn reset_admin_feed_compat_metrics(
    _req: HttpRequest,
    _i18n: web::Data<I18n>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    let snapshot = FEED_COMPAT_METRICS_RUNTIME.reset();
    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        json!({
            "performed": true,
            "feed_compat_send_calls": snapshot.feed_compat_send_calls,
            "feed_compat_forward_calls": snapshot.feed_compat_forward_calls,
            "feed_compat_total_calls": snapshot.feed_compat_total_calls,
            "updated_at_unix": snapshot.updated_at_unix
        }),
    ))
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminDlqListQuery {
    pub limit: Option<u32>,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminDlqReplayBody {
    pub id: String,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminClusterNodeItem {
    pub node_id: u64,
    pub address: String,
    pub status: String,
    pub available: bool,
    pub local: bool,
    pub owned_shards: Vec<u32>,
    pub owned_shard_count: usize,
    pub heartbeat_age_ms: u128,
    pub uptime_seconds: u64,
    pub metadata: serde_json::Value,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminClusterShardItem {
    pub shard_id: u32,
    pub node_id: u64,
    pub node_address: Option<String>,
    pub node_status: Option<String>,
    pub local: bool,
    pub primary: bool,
}

#[cfg(feature = "im")]
#[derive(Debug, Deserialize)]
pub struct AdminClusterFailoverBody {
    pub node_id: u64,
    pub strategy: Option<String>,
    pub graceful: Option<bool>,
}

#[cfg(feature = "im")]
#[derive(Debug, Serialize)]
pub struct AdminClusterFailoverResult {
    pub performed: bool,
    pub graceful: bool,
    pub failed_node_id: u64,
    pub strategy: String,
    pub reassigned_count: usize,
    pub reassigned: Vec<AdminClusterShardItem>,
}

#[cfg(feature = "im")]
#[derive(Debug, PartialEq, Eq)]
enum AdminClusterFailoverError {
    InvalidStrategy,
    LocalNodeDenied,
    NodeNotFound,
    NoAliveTarget,
}

#[cfg(feature = "im")]
fn admin_cluster_unavailable_response(i18n: &I18n, locale: &str) -> HttpResponse {
    ErrorResponse::new(ErrorCode::General, i18n.error(locale, "general"))
        .with_details(json!({
            "detail": "cluster runtime is not enabled; set Updates cluster_total_shards > 1 to enable cluster control plane"
        }))
        .to_response(StatusCode::SERVICE_UNAVAILABLE)
}

#[cfg(feature = "im")]
fn admin_cluster_node_item(info: ClusterNodeInfo, local_node_id: u64) -> AdminClusterNodeItem {
    let available = info.is_available();
    AdminClusterNodeItem {
        node_id: info.node_id,
        address: info.address,
        status: info.status.as_str().to_string(),
        available,
        local: info.node_id == local_node_id,
        owned_shard_count: info.owned_shards.len(),
        owned_shards: info.owned_shards,
        heartbeat_age_ms: info.last_heartbeat.elapsed().as_millis(),
        uptime_seconds: info.started_at.elapsed().as_secs(),
        metadata: json!(info.metadata),
    }
}

#[cfg(feature = "im")]
fn admin_cluster_shard_items(
    registry: &dyn ClusterRegistry,
    local_node_id: u64,
) -> Vec<AdminClusterShardItem> {
    let mut items: Vec<AdminClusterShardItem> = registry
        .shard_map()
        .into_iter()
        .map(|assignment| {
            let node = registry.get_node(assignment.node_id);
            AdminClusterShardItem {
                shard_id: assignment.shard_id,
                node_id: assignment.node_id,
                node_address: node.as_ref().map(|item| item.address.clone()),
                node_status: node.map(|item| item.status.as_str().to_string()),
                local: assignment.node_id == local_node_id,
                primary: assignment.is_primary,
            }
        })
        .collect();
    items.sort_by_key(|item| item.shard_id);
    items
}

#[cfg(feature = "im")]
fn parse_admin_failover_strategy(
    value: Option<&str>,
) -> Result<FailoverStrategy, AdminClusterFailoverError> {
    match value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("least_loaded")
    {
        "least_loaded" | "least-loaded" | "leastLoaded" => Ok(FailoverStrategy::LeastLoaded),
        "round_robin" | "round-robin" | "roundRobin" => Ok(FailoverStrategy::RoundRobin),
        _ => Err(AdminClusterFailoverError::InvalidStrategy),
    }
}

#[cfg(feature = "im")]
fn admin_failover_strategy_name(strategy: FailoverStrategy) -> &'static str {
    match strategy {
        FailoverStrategy::RoundRobin => "round_robin",
        FailoverStrategy::LeastLoaded => "least_loaded",
    }
}

#[cfg(feature = "im")]
fn run_admin_cluster_failover(
    registry: SharedClusterRegistry,
    local_node_id: u64,
    node_id: u64,
    strategy: FailoverStrategy,
    graceful: bool,
) -> Result<AdminClusterFailoverResult, AdminClusterFailoverError> {
    if node_id == local_node_id {
        return Err(AdminClusterFailoverError::LocalNodeDenied);
    }
    if registry.get_node(node_id).is_none() {
        return Err(AdminClusterFailoverError::NodeNotFound);
    }

    let coordinator = FailoverCoordinator::new(registry.clone(), strategy, local_node_id);
    let event = if graceful {
        coordinator.handle_graceful_leave(node_id)
    } else {
        registry.set_node_status(node_id, NodeStatus::Dead);
        coordinator.handle_node_failure(node_id)
    }
    .ok_or(AdminClusterFailoverError::NoAliveTarget)?;

    let reassigned = event
        .reassigned
        .into_iter()
        .map(|(shard_id, owner)| {
            let node = registry.get_node(owner);
            AdminClusterShardItem {
                shard_id,
                node_id: owner,
                node_address: node.as_ref().map(|item| item.address.clone()),
                node_status: node.map(|item| item.status.as_str().to_string()),
                local: owner == local_node_id,
                primary: true,
            }
        })
        .collect::<Vec<_>>();

    Ok(AdminClusterFailoverResult {
        performed: true,
        graceful,
        failed_node_id: event.failed_node_id,
        strategy: admin_failover_strategy_name(strategy).to_string(),
        reassigned_count: reassigned.len(),
        reassigned,
    })
}

#[cfg(feature = "im")]
fn updates_event_kind_name(event: &crate::updates::types::UpdatesEvent) -> &'static str {
    match event {
        crate::updates::types::UpdatesEvent::WritePts(_) => "WritePts",
        crate::updates::types::UpdatesEvent::WriteQts(_) => "WriteQts",
        crate::updates::types::UpdatesEvent::WriteChannel(_) => "WriteChannel",
        crate::updates::types::UpdatesEvent::WriteDeviceSeqUpdate { .. } => "WriteDeviceSeqUpdate",
        crate::updates::types::UpdatesEvent::PushNotification(_) => "PushNotification",
        crate::updates::types::UpdatesEvent::TracedPushNotification { .. } => "PushNotification",
        crate::updates::types::UpdatesEvent::DeviceOnline { .. } => "DeviceOnline",
        crate::updates::types::UpdatesEvent::DeviceOffline { .. } => "DeviceOffline",
        crate::updates::types::UpdatesEvent::DeviceLogout { .. } => "DeviceLogout",
        crate::updates::types::UpdatesEvent::AdminDisconnectUserConnections { .. } => {
            "AdminDisconnectUserConnections"
        }
        crate::updates::types::UpdatesEvent::AuthorizationSessionRevoked { .. } => {
            "AuthorizationSessionRevoked"
        }
        crate::updates::types::UpdatesEvent::AuthorizationPolicyChanged { .. } => {
            "AuthorizationPolicyChanged"
        }
        crate::updates::types::UpdatesEvent::ModerationReportCreated { .. } => {
            "ModerationReportCreated"
        }
        crate::updates::types::UpdatesEvent::QtsConfirmed { .. } => "QtsConfirmed",
    }
}

#[cfg(feature = "im")]
/// GET /api/v1/admin/event-bus/dlq
#[get("/api/v1/admin/event-bus/dlq")]
pub async fn list_admin_event_bus_dlq(
    _req: HttpRequest,
    i18n: web::Data<I18n>,
    query: web::Query<AdminDlqListQuery>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    let limit = query.limit.unwrap_or(100).clamp(1, 1000) as usize;
    let store = crate::updates::event_bus::dead_letter_store::global_dead_letter_store();
    match store.list(limit) {
        Ok(records) => {
            let items: Vec<serde_json::Value> = records
                .into_iter()
                .map(|record| {
                    json!({
                        "id": record.id,
                        "event_type": updates_event_kind_name(&record.event),
                        "retry_count": record.retry_count,
                        "reason": record.reason,
                        "created_at": record.created_at,
                    })
                })
                .collect();
            HttpResponse::Ok().json(SuccessResponse::with_data(
                "success".to_string(),
                json!({
                    "count": items.len(),
                    "items": items,
                }),
            ))
        }
        Err(err) => ErrorResponse::new(ErrorCode::General, i18n.error("zh-CN", "general"))
            .with_details(json!({ "detail": err.to_string() }))
            .to_response(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

#[cfg(feature = "im")]
/// POST /api/v1/admin/event-bus/dlq/replay
///
/// 当前实现为“取出并返回摘要”模式，用于人工重放。
#[post("/api/v1/admin/event-bus/dlq/replay")]
pub async fn replay_admin_event_bus_dlq(
    _req: HttpRequest,
    i18n: web::Data<I18n>,
    body: web::Json<AdminDlqReplayBody>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    if body.id.trim().is_empty() {
        return ErrorResponse::new(
            ErrorCode::InvalidParams,
            i18n.error("zh-CN", "invalid_params"),
        )
        .with_details(json!({ "detail": "id is required" }))
        .to_response(StatusCode::BAD_REQUEST);
    }

    let store = crate::updates::event_bus::dead_letter_store::global_dead_letter_store();
    match store.take(body.id.trim()) {
        Ok(Some(record)) => HttpResponse::Ok().json(SuccessResponse::with_data(
            "success".to_string(),
            json!({
                "replayed": true,
                "mode": "manual",
                "id": record.id,
                "event_type": updates_event_kind_name(&record.event),
                "retry_count": record.retry_count,
                "reason": record.reason,
                "created_at": record.created_at,
            }),
        )),
        Ok(None) => ErrorResponse::new(
            ErrorCode::ResourceNotFound,
            i18n.error("zh-CN", "resource_not_found"),
        )
        .with_details(json!({ "detail": "dlq event not found" }))
        .to_response(StatusCode::NOT_FOUND),
        Err(err) => ErrorResponse::new(ErrorCode::General, i18n.error("zh-CN", "general"))
            .with_details(json!({ "detail": err.to_string() }))
            .to_response(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

#[cfg(feature = "im")]
/// GET /api/v1/admin/cluster/nodes
#[get("/api/v1/admin/cluster/nodes")]
pub async fn list_admin_cluster_nodes(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    _user: AuthenticatedUser,
    _permission: Permission,
    cluster_runtime: Option<web::Data<Arc<ClusterRuntime>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let Some(runtime) = cluster_runtime else {
        return admin_cluster_unavailable_response(&i18n, &locale);
    };

    let mut items = runtime
        .registry
        .list_nodes()
        .into_iter()
        .map(|node| admin_cluster_node_item(node, runtime.local_node_id))
        .collect::<Vec<_>>();
    items.sort_by_key(|item| item.node_id);

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        json!({
            "local_node_id": runtime.local_node_id,
            "count": items.len(),
            "items": items,
        }),
    ))
}

#[cfg(feature = "im")]
/// GET /api/v1/admin/cluster/shards
#[get("/api/v1/admin/cluster/shards")]
pub async fn list_admin_cluster_shards(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    _user: AuthenticatedUser,
    _permission: Permission,
    cluster_runtime: Option<web::Data<Arc<ClusterRuntime>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let Some(runtime) = cluster_runtime else {
        return admin_cluster_unavailable_response(&i18n, &locale);
    };

    let items = admin_cluster_shard_items(runtime.registry.as_ref(), runtime.local_node_id);
    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        json!({
            "local_node_id": runtime.local_node_id,
            "count": items.len(),
            "items": items,
        }),
    ))
}

#[cfg(feature = "im")]
/// POST /api/v1/admin/cluster/failover
#[post("/api/v1/admin/cluster/failover")]
pub async fn trigger_admin_cluster_failover(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    body: web::Json<AdminClusterFailoverBody>,
    _user: AuthenticatedUser,
    _permission: Permission,
    cluster_runtime: Option<web::Data<Arc<ClusterRuntime>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let Some(runtime) = cluster_runtime else {
        return admin_cluster_unavailable_response(&i18n, &locale);
    };

    let strategy = match parse_admin_failover_strategy(body.strategy.as_deref()) {
        Ok(strategy) => strategy,
        Err(AdminClusterFailoverError::InvalidStrategy) => {
            return ErrorResponse::new(
                ErrorCode::InvalidParams,
                i18n.error(&locale, "invalid_params"),
            )
            .with_details(json!({
                "detail": "strategy must be least_loaded or round_robin"
            }))
            .to_response(StatusCode::BAD_REQUEST);
        }
        Err(_) => unreachable!("strategy parser only returns InvalidStrategy"),
    };

    match run_admin_cluster_failover(
        runtime.registry.clone(),
        runtime.local_node_id,
        body.node_id,
        strategy,
        body.graceful.unwrap_or(false),
    ) {
        Ok(result) => HttpResponse::Ok().json(SuccessResponse::with_data(
            "success".to_string(),
            json!(result),
        )),
        Err(AdminClusterFailoverError::LocalNodeDenied) => ErrorResponse::new(
            ErrorCode::InvalidParams,
            i18n.error(&locale, "invalid_params"),
        )
        .with_details(json!({
            "detail": "refusing to fail over the local admin node from its own control plane"
        }))
        .to_response(StatusCode::BAD_REQUEST),
        Err(AdminClusterFailoverError::NodeNotFound) => ErrorResponse::new(
            ErrorCode::ResourceNotFound,
            i18n.error(&locale, "resource_not_found"),
        )
        .with_details(json!({ "detail": "cluster node not found" }))
        .to_response(StatusCode::NOT_FOUND),
        Err(AdminClusterFailoverError::NoAliveTarget) => {
            ErrorResponse::new(ErrorCode::General, i18n.error(&locale, "general"))
                .with_details(json!({ "detail": "no alive cluster node can take over shards" }))
                .to_response(StatusCode::CONFLICT)
        }
        Err(AdminClusterFailoverError::InvalidStrategy) => unreachable!("validated above"),
    }
}

/// GET /api/v1/admin/analytics/overview
#[get("/api/v1/admin/analytics/overview")]
pub async fn get_admin_analytics_overview(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    analytics: Option<web::Data<Arc<AnalyticsQueryService>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let analytics = match analytics {
        Some(service) => service,
        None => {
            return analytics_configuration_error_response(
                &i18n,
                &locale,
                "analytics query service is not configured",
            );
        }
    };

    let today = Utc::now().date_naive();
    let start_date = today - chrono::Duration::days(6);
    let year = today.year();
    let month = today.month();

    let dau = match analytics.get_dau(user.tenant_id, None, today).await {
        Ok(value) => value,
        Err(err) => {
            return analytics_configuration_error_response(&i18n, &locale, &err.to_string());
        }
    };
    let mau = match analytics.get_mau(user.tenant_id, None, year, month).await {
        Ok(value) => value,
        Err(err) => {
            return analytics_configuration_error_response(&i18n, &locale, &err.to_string());
        }
    };
    let dau_trend = match analytics
        .get_dau_trend(user.tenant_id, None, start_date, today)
        .await
    {
        Ok(value) => value,
        Err(err) => {
            return analytics_configuration_error_response(&i18n, &locale, &err.to_string());
        }
    };
    let registrations = match analytics
        .get_registration_stats(user.tenant_id, None, start_date, today)
        .await
    {
        Ok(value) => value,
        Err(err) => {
            return analytics_configuration_error_response(&i18n, &locale, &err.to_string());
        }
    };

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        json!({
            "dau_today": dau,
            "mau_current_month": mau,
            "range_start_date": start_date,
            "range_end_date": today,
            "dau_trend": dau_trend,
            "registrations": registrations
        }),
    ))
}

#[cfg(feature = "im")]
fn map_matchmaking_error(
    i18n: &I18n,
    locale: &str,
    err: crate::messaging::matchmaking_service::MatchmakingError,
) -> HttpResponse {
    use crate::messaging::matchmaking_service::MatchmakingError;

    match err {
        MatchmakingError::PermissionDenied(message) => {
            let code = ErrorCode::PermissionDenied;
            let msg = i18n.error(locale, code.i18n_key());
            ErrorResponse::new(code, msg)
                .with_details(json!({ "detail": message }))
                .to_response(code.http_status())
        }
        MatchmakingError::NotFound(id) => {
            let code = ErrorCode::ResourceNotFound;
            let msg = i18n.error(locale, code.i18n_key());
            ErrorResponse::new(code, msg)
                .with_details(json!({ "matchmaking_id": id }))
                .to_response(code.http_status())
        }
        MatchmakingError::Full { filled, total } => {
            let code = ErrorCode::InvalidParams;
            let msg = i18n.error(locale, code.i18n_key());
            ErrorResponse::new(code, msg)
                .with_details(json!({
                    "reason": "matchmaking_full",
                    "filled": filled,
                    "total": total,
                }))
                .to_response(code.http_status())
        }
        MatchmakingError::InvalidTransition { from, to } => {
            let code = ErrorCode::InvalidParams;
            let msg = i18n.error(locale, code.i18n_key());
            ErrorResponse::new(code, msg)
                .with_details(json!({
                    "reason": "invalid_transition",
                    "from": from.to_string(),
                    "to": to.to_string(),
                }))
                .to_response(code.http_status())
        }
        MatchmakingError::Validation(message) => {
            let code = ErrorCode::InvalidParams;
            let msg = i18n.error(locale, code.i18n_key());
            ErrorResponse::new(code, msg)
                .with_details(json!({ "detail": message }))
                .to_response(code.http_status())
        }
        MatchmakingError::Repository(message) => {
            log::error!("matchmaking repository error: {}", message);
            let detail = message.to_string();
            let code = ErrorCode::General;
            let msg = i18n.error(locale, code.i18n_key());
            ErrorResponse::new(code, msg)
                .with_details(json!({
                    "reason": "matchmaking_repository_error",
                    "detail": detail,
                }))
                .to_response(code.http_status())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_pagination_applies_defaults_and_limits() {
        let default_page = normalize_pagination(None, None);
        assert_eq!(default_page.page, 1);
        assert_eq!(default_page.page_size, 50);

        let clamped = normalize_pagination(Some(0), Some(500));
        assert_eq!(clamped.page, 1);
        assert_eq!(clamped.page_size, 200);
    }

    #[cfg(feature = "im")]
    #[test]
    fn map_admin_report_item_maps_core_fields() {
        let now = Utc::now();
        let item = map_admin_report_item(crate::repository::chat_channel_entities::ReportEntity {
            id: 42,
            tenant_id: uuid::Uuid::new_v4(),
            app_id: 1,
            reporter_user_id: Some(1001),
            idempotency_key: "2222222222222222222222222222222222222222222222222222222222222222".to_string(),
            target_type: "message".to_string(),
            target_id: Some("msg-42".to_string()),
            reason: Some("spam".to_string()),
            details: Some(json!({ "k": "v" })),
            status: ReportStatus::Resolved,
            reviewed_by: Some("admin".to_string()),
            review_reason: Some("verified".to_string()),
            reviewed_at: Some(now),
            created_at: now,
            updated_at: now,
        });

        assert_eq!(item.id, 42);
        assert_eq!(item.status, "resolved");
        assert_eq!(item.resource_id.as_deref(), Some("msg-42"));
        assert_eq!(item.details, Some(json!({ "k": "v" })));
    }

    #[test]
    fn csv_escape_field_handles_quotes_and_new_lines() {
        let escaped = csv_escape_field("line1\n\"line2\",ok");
        assert_eq!(escaped, "\"line1\n\"\"line2\"\",ok\"");
    }

    #[cfg(feature = "im")]
    #[test]
    fn build_admin_reports_csv_contains_header_and_rows() {
        let now = Utc::now();
        let csv =
            build_admin_reports_csv(&[crate::repository::chat_channel_entities::ReportEntity {
                id: 7,
                tenant_id: uuid::Uuid::new_v4(),
                app_id: 1,
                reporter_user_id: Some(1001),
                idempotency_key: "3333333333333333333333333333333333333333333333333333333333333333".to_string(),
                target_type: "message".to_string(),
                target_id: Some("msg-7".to_string()),
                reason: Some("spam,links".to_string()),
                details: Some(json!({ "note": "contains \"quote\"" })),
                status: ReportStatus::Open,
                reviewed_by: None,
                review_reason: None,
                reviewed_at: None,
                created_at: now,
                updated_at: now,
            }]);
        assert!(
            csv.starts_with(
                "id,status,target_type,target_id,reporter_user_id,reason,reviewed_by,review_reason,created_at,reviewed_at,details\n"
            ),
            "csv must include expected header"
        );
        assert!(
            csv.contains("7,open,message,msg-7,1001,\"spam,links\""),
            "csv must include escaped report payload row"
        );
    }

    #[test]
    fn build_admin_audits_csv_contains_header_and_escaped_details() {
        let now = Utc::now();
        let audit = AuditLog::new(
            uuid::Uuid::new_v4(),
            1001,
            AuditAction::Export,
            "audit_logs".to_string(),
            Some("export-1".to_string()),
        )
        .with_platform_id(Some("web".to_string()))
        .with_ip_address(Some("127.0.0.1".to_string()))
        .with_error("contains,comma".to_string())
        .with_details(json!({ "note": "contains \"quote\"" }));
        let audit = AuditLog {
            created_at: now,
            ..audit
        };

        let csv = build_admin_audits_csv(&[audit]);
        assert!(
            csv.starts_with(
                "id,tenant_id,platform_id,user_id,action,resource_type,resource_id,success,ip_address,user_agent,error_message,created_at,details\n"
            ),
            "audit csv must include expected header"
        );
        assert!(
            csv.contains("web,1001,export,audit_logs,export-1,false,127.0.0.1"),
            "audit csv must include core audit fields"
        );
        assert!(
            csv.contains("\"contains,comma\""),
            "audit csv must escape comma-containing error messages"
        );
        assert!(
            csv.contains("{\"\"note\"\":\"\"contains \\\"") && csv.contains("quote"),
            "audit csv must escape JSON details"
        );
    }

    #[cfg(feature = "im")]
    #[test]
    fn map_admin_user_profile_maps_nickname_from_real_name() {
        let now = Utc::now();
        let item = map_admin_user_profile(
            UserEntity {
                id: 1001,
                tenant_id: uuid::Uuid::new_v4(),
                username: "player_one".to_string(),
                email: "player@example.com".to_string(),
                password_hash: "hidden".to_string(),
                real_name: Some("Captain".to_string()),
                avatar: Some("https://cdn.example/avatar.webp".to_string()),
                phone: Some("+8613800000000".to_string()),
                is_active: true,
                created_at: now,
                updated_at: now,
                deleted_at: None,
            },
            StoredProfileMetadata {
                about: None,
                gender: Some("male".to_string()),
                age: Some(28),
                region: Some("Hangzhou".to_string()),
            },
        );

        assert_eq!(item.username, "player_one");
        assert_eq!(item.nickname.as_deref(), Some("Captain"));
        assert_eq!(
            item.avatar.as_deref(),
            Some("https://cdn.example/avatar.webp")
        );
        assert_eq!(item.gender.as_deref(), Some("male"));
        assert_eq!(item.age, Some(28));
        assert_eq!(item.region.as_deref(), Some("Hangzhou"));
    }

    #[test]
    fn normalize_optional_text_trims_and_filters_empty() {
        assert_eq!(
            normalize_optional_text(Some("  player  ".to_string())),
            Some("player".to_string())
        );
        assert_eq!(normalize_optional_text(Some("   ".to_string())), None);
        assert_eq!(normalize_optional_text(None), None);
    }

    #[cfg(feature = "im")]
    #[test]
    fn parse_preferred_creator_ids_accepts_and_deduplicates() {
        let parsed = parse_preferred_creator_ids_query(Some(" 7,9,7, 11 ")).unwrap();
        let set = parsed.expect("should parse positive ids");
        assert_eq!(set.len(), 3);
        assert!(set.contains(&7));
        assert!(set.contains(&9));
        assert!(set.contains(&11));
    }

    #[cfg(feature = "im")]
    #[test]
    fn parse_preferred_creator_ids_rejects_invalid_or_non_positive() {
        let err = parse_preferred_creator_ids_query(Some("x,2")).unwrap_err();
        assert!(err.contains("invalid preferred_creator_id"));
        let err = parse_preferred_creator_ids_query(Some("0")).unwrap_err();
        assert!(err.contains("must be positive"));
    }

    #[cfg(feature = "im")]
    #[test]
    fn normalize_positive_ids_deduplicates_and_filters_non_positive() {
        let normalized = normalize_positive_ids(vec![3, 0, -1, 3, 5, 2, 5]);
        assert_eq!(normalized, vec![3, 5, 2]);
    }

    #[cfg(feature = "im")]
    #[test]
    fn normalize_positive_ids_empty_when_no_valid_values() {
        let normalized = normalize_positive_ids(vec![0, -1, -8]);
        assert!(normalized.is_empty());
    }

    #[cfg(feature = "im")]
    #[test]
    fn tenant_app_mapping_identity_allows_negative_and_positive_nonzero_app_ids() {
        let tenant_id = uuid::Uuid::new_v4();

        assert!(valid_tenant_app_mapping_identity(tenant_id, -10));
        assert!(valid_tenant_app_mapping_identity(tenant_id, 600));
        assert!(!valid_tenant_app_mapping_identity(tenant_id, 0));
        assert!(!valid_tenant_app_mapping_identity(uuid::Uuid::nil(), -10));
    }

    #[cfg(feature = "im")]
    #[test]
    fn build_admin_assistant_commands_config_contains_core_commands() {
        let config = build_admin_assistant_commands_config();
        assert!(config.commands.len() >= 6);
        assert!(
            config.commands.iter().any(|item| item.command == "/help"),
            "expected /help command in assistant catalog"
        );
        assert!(
            config.commands.iter().all(|item| {
                if item.command == "/help" {
                    item.enabled
                } else {
                    true
                }
            }),
            "expected /help command enabled by default"
        );
    }

    #[cfg(feature = "im")]
    #[test]
    fn admin_cluster_shard_items_include_node_status_and_local_flag() {
        let registry: SharedClusterRegistry = Arc::new(
            crate::cluster::InMemoryClusterRegistry::new(10, "http://node10:8080".to_string(), 4),
        );
        let mut remote = ClusterNodeInfo::new(20, "http://node20:8080".to_string());
        remote.status = NodeStatus::Alive;
        registry.register_node(remote);
        registry.assign_shards(&[crate::cluster::ShardAssignment {
            shard_id: 2,
            node_id: 20,
            is_primary: true,
        }]);

        let items = admin_cluster_shard_items(registry.as_ref(), 10);
        let shard_two = items
            .iter()
            .find(|item| item.shard_id == 2)
            .expect("shard 2 should be present");
        assert_eq!(shard_two.node_id, 20);
        assert_eq!(shard_two.node_status.as_deref(), Some("alive"));
        assert!(!shard_two.local);
        assert!(shard_two.primary);
    }

    #[cfg(feature = "im")]
    #[test]
    fn run_admin_cluster_failover_reassigns_remote_shards() {
        let registry: SharedClusterRegistry = Arc::new(
            crate::cluster::InMemoryClusterRegistry::new(10, "http://node10:8080".to_string(), 4),
        );
        let mut remote = ClusterNodeInfo::new(20, "http://node20:8080".to_string());
        remote.status = NodeStatus::Alive;
        remote.owned_shards = vec![2, 3];
        registry.register_node(remote);
        registry.assign_shards(&[
            crate::cluster::ShardAssignment {
                shard_id: 2,
                node_id: 20,
                is_primary: true,
            },
            crate::cluster::ShardAssignment {
                shard_id: 3,
                node_id: 20,
                is_primary: true,
            },
        ]);

        let result = run_admin_cluster_failover(
            registry.clone(),
            10,
            20,
            FailoverStrategy::LeastLoaded,
            false,
        )
        .expect("remote failover should be allowed");

        assert!(result.performed);
        assert_eq!(result.failed_node_id, 20);
        assert_eq!(result.reassigned_count, 2);
        assert_eq!(registry.get_node_for_shard(2), Some(10));
        assert_eq!(registry.get_node_for_shard(3), Some(10));
        assert_eq!(registry.get_node(20).unwrap().status, NodeStatus::Dead);
    }

    #[cfg(feature = "im")]
    #[test]
    fn run_admin_cluster_failover_rejects_local_node() {
        let registry: SharedClusterRegistry = Arc::new(
            crate::cluster::InMemoryClusterRegistry::new(10, "http://node10:8080".to_string(), 4),
        );

        let err =
            run_admin_cluster_failover(registry, 10, 10, FailoverStrategy::LeastLoaded, false)
                .unwrap_err();
        assert_eq!(err, AdminClusterFailoverError::LocalNodeDenied);
    }

    #[cfg(feature = "im")]
    #[test]
    fn parse_admin_failover_strategy_accepts_supported_aliases() {
        assert_eq!(
            parse_admin_failover_strategy(Some("round-robin")).unwrap(),
            FailoverStrategy::RoundRobin
        );
        assert_eq!(
            parse_admin_failover_strategy(Some("leastLoaded")).unwrap(),
            FailoverStrategy::LeastLoaded
        );
        assert_eq!(
            parse_admin_failover_strategy(None).unwrap(),
            FailoverStrategy::LeastLoaded
        );
        assert_eq!(
            parse_admin_failover_strategy(Some("random")).unwrap_err(),
            AdminClusterFailoverError::InvalidStrategy
        );
    }
}

/// Configure admin routes
///
/// IM / users / tenant-app / cluster / updates views are registered only with feature `im`
/// (backend-copy-plan §2.2, §9); registration order is unchanged so static paths stay ahead of
/// dynamic ones.
pub fn configure(cfg: &mut web::ServiceConfig) {
    #[cfg(feature = "im")]
    cfg.service(create_admin_user_profile)
        .service(list_admin_users)
        .service(list_admin_user_devices)
        .service(revoke_admin_user_device_token)
        .service(list_admin_user_sessions)
        .service(revoke_admin_user_session)
        .service(revoke_admin_user_sessions_for_user)
        .service(disconnect_admin_user_connections)
        .service(get_admin_user_profile)
        .service(update_admin_user_profile)
        .service(delete_admin_user_profile)
        .service(list_admin_tenant_app_mappings)
        .service(upsert_admin_tenant_app_mapping)
        .service(delete_admin_tenant_app_mapping)
        .service(list_admin_chats)
        .service(get_admin_chat)
        .service(list_admin_chat_participants)
        .service(create_admin_chat)
        .service(update_admin_chat)
        .service(delete_admin_chat)
        .service(search_admin_messages)
        .service(list_admin_message_history)
        .service(list_admin_message_delivery)
        .service(moderate_admin_message)
        .service(list_admin_protocol_methods)
        .service(get_admin_updates_diagnostic_state)
        .service(list_admin_reports)
        .service(export_admin_reports_csv)
        .service(resolve_admin_report)
        .service(reject_admin_report)
        .service(list_admin_moderation_keywords)
        .service(create_admin_moderation_keyword)
        .service(update_admin_moderation_keyword)
        .service(delete_admin_moderation_keyword)
        .service(batch_update_admin_moderation_keywords)
        .service(batch_delete_admin_moderation_keywords);
    cfg.service(list_admin_audits).service(export_admin_audits_csv);
    #[cfg(feature = "im")]
    cfg.service(get_admin_metrics)
        .service(report_admin_feed_compat_metrics)
        .service(reset_admin_feed_compat_metrics)
        .service(list_admin_event_bus_dlq)
        .service(replay_admin_event_bus_dlq)
        .service(list_admin_cluster_nodes)
        .service(list_admin_cluster_shards)
        .service(trigger_admin_cluster_failover);
    cfg.service(get_admin_analytics_overview)
        .service(get_admin_analytics_platform_overview)
        .service(get_admin_analytics_platform_tenants)
        .service(get_admin_analytics_users_dau)
        .service(get_admin_analytics_users_mau)
        .service(get_admin_analytics_users_trend)
        .service(get_admin_analytics_users_registrations)
        .service(get_admin_analytics_users_distribution)
        .service(get_admin_analytics_messages_volume)
        .service(get_admin_analytics_messages_trend)
        .service(get_admin_analytics_files_overview)
        .service(get_admin_analytics_files_storage_trend)
        .service(export_admin_analytics_csv);
}
