const ADMIN_MESSAGE_SEARCH_CANDIDATE_LIMIT: u32 = 500;
const ADMIN_MESSAGE_HISTORY_CANDIDATE_LIMIT: u32 = 1_000;
const OFFLINE_APP_ID_METADATA_KEY: &str = "storage_app_id";

/// GET /api/v1/admin/messages/search
#[get("/api/v1/admin/messages/search")]
pub async fn search_admin_messages(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    query: web::Query<AdminMessageSearchQuery>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let pagination = normalize_pagination(query.page, query.page_size);
    let sender_id = query.sender_id.filter(|value| *value > 0);
    let target_type = normalize_optional_text(query.target_type.clone());
    let target_id = normalize_optional_text(query.target_id.clone());
    let message_type =
        normalize_optional_text(query.message_type.clone()).map(|value| value.to_ascii_lowercase());
    let keyword = normalize_optional_text(query.q.clone()).map(|value| value.to_ascii_lowercase());

    if sender_id.is_none() && !(target_type.is_some() && target_id.is_some()) {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({
                "detail": "sender_id or target_type+target_id is required for bounded message search",
            }))
            .to_response(code.http_status());
    }

    if user.tenant_id != uuid::Uuid::nil() {
        let Some(app_id) = query.app_id else {
            let code = ErrorCode::InvalidParams;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg)
                .with_details(json!({
                    "detail": "app_id is required for tenant scoped message search",
                }))
                .to_response(code.http_status());
        };

        match tenant_can_access_app_id(messaging_service.get_ref(), user.tenant_id, app_id).await {
            Ok(true) => {}
            Ok(false) => {
                let code = ErrorCode::PermissionDenied;
                let msg = i18n.error(&locale, code.i18n_key());
                return ErrorResponse::new(code, msg)
                    .with_details(json!({
                        "detail": "app_id is not mapped to current tenant",
                    }))
                    .to_response(code.http_status());
            }
            Err(err) => return repository_error_response(&i18n, &locale, err),
        }
    }

    let message_repo = messaging_service
        .repository_manager()
        .database_manager()
        .message_repository();

    let mut candidates = if let Some(sender_id) = sender_id {
        let candidate_page_size = pagination
            .offset()
            .saturating_add(pagination.page_size)
            .min(ADMIN_MESSAGE_SEARCH_CANDIDATE_LIMIT)
            .max(pagination.page_size);
        match message_repo
            .find_by_user(sender_id, Pagination::new(1, candidate_page_size))
            .await
        {
            Ok(result) => result.items,
            Err(err) => return repository_error_response(&i18n, &locale, err),
        }
    } else {
        match message_repo
            .find_latest_by_target(
                target_type.as_deref().unwrap_or_default(),
                target_id.as_deref().unwrap_or_default(),
                ADMIN_MESSAGE_SEARCH_CANDIDATE_LIMIT,
            )
            .await
        {
            Ok(items) => items,
            Err(err) => return repository_error_response(&i18n, &locale, err),
        }
    };

    candidates.retain(|message| {
        if let Some(app_id) = query.app_id {
            if message.app_id != app_id {
                return false;
            }
        }
        if let Some(expected_type) = target_type.as_deref() {
            if !message.target_type.eq_ignore_ascii_case(expected_type) {
                return false;
            }
        }
        if let Some(expected_target_id) = target_id.as_deref() {
            if message.target_id.as_deref() != Some(expected_target_id) {
                return false;
            }
        }
        if let Some(expected_message_type) = message_type.as_deref() {
            if message.message_type.to_ascii_lowercase() != expected_message_type {
                return false;
            }
        }
        if let Some(keyword) = keyword.as_deref() {
            let metadata = message
                .metadata
                .as_ref()
                .map(|value| value.to_string())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let content = message.content.to_ascii_lowercase();
            let target = message
                .target_id
                .as_deref()
                .unwrap_or_default()
                .to_ascii_lowercase();
            return content.contains(keyword)
                || metadata.contains(keyword)
                || target.contains(keyword)
                || message.id.to_string().contains(keyword);
        }
        true
    });
    candidates.sort_by_key(|item| std::cmp::Reverse(item.created_at));

    let total = candidates.len() as i64;
    let start = pagination.offset() as usize;
    let page_size = pagination.page_size as usize;
    let items = candidates
        .into_iter()
        .skip(start)
        .take(page_size)
        .map(|message| map_admin_message_search_item(message, "message_repository"))
        .collect::<Vec<_>>();

    HttpResponse::Ok().json(PagedResponse::new(
        "success".to_string(),
        items,
        pagination.page as i32,
        pagination.page_size as i32,
        total,
    ))
}

/// GET /api/v1/admin/messages/history
#[get("/api/v1/admin/messages/history")]
pub async fn list_admin_message_history(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    query: web::Query<AdminMessageHistoryQuery>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let pagination = normalize_pagination(query.page, query.page_size);
    let Some(target_type) = normalize_optional_text(query.target_type.clone()) else {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "target_type is required" }))
            .to_response(code.http_status());
    };
    let Some(target_id) = normalize_optional_text(query.target_id.clone()) else {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "target_id is required" }))
            .to_response(code.http_status());
    };

    if user.tenant_id != uuid::Uuid::nil() {
        let Some(app_id) = query.app_id else {
            let code = ErrorCode::InvalidParams;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg)
                .with_details(json!({
                    "detail": "app_id is required for tenant scoped message history",
                }))
                .to_response(code.http_status());
        };

        match tenant_can_access_app_id(messaging_service.get_ref(), user.tenant_id, app_id).await {
            Ok(true) => {}
            Ok(false) => {
                let code = ErrorCode::PermissionDenied;
                let msg = i18n.error(&locale, code.i18n_key());
                return ErrorResponse::new(code, msg)
                    .with_details(json!({
                        "detail": "app_id is not mapped to current tenant",
                    }))
                    .to_response(code.http_status());
            }
            Err(err) => return repository_error_response(&i18n, &locale, err),
        }
    }

    let message_repo = messaging_service
        .repository_manager()
        .database_manager()
        .message_repository();
    let mut messages = match message_repo
        .find_latest_by_target(
            &target_type,
            &target_id,
            ADMIN_MESSAGE_HISTORY_CANDIDATE_LIMIT,
        )
        .await
    {
        Ok(items) => items,
        Err(err) => return repository_error_response(&i18n, &locale, err),
    };

    let message_type =
        normalize_optional_text(query.message_type.clone()).map(|value| value.to_ascii_lowercase());
    let keyword = normalize_optional_text(query.q.clone()).map(|value| value.to_ascii_lowercase());
    messages.retain(|message| {
        if let Some(app_id) = query.app_id {
            if message.app_id != app_id {
                return false;
            }
        }
        if let Some(before) = query.before_created_at {
            if message.created_at >= before {
                return false;
            }
        }
        if let Some(expected_message_type) = message_type.as_deref() {
            if message.message_type.to_ascii_lowercase() != expected_message_type {
                return false;
            }
        }
        if let Some(keyword) = keyword.as_deref() {
            let metadata = message
                .metadata
                .as_ref()
                .map(|value| value.to_string())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let content = message.content.to_ascii_lowercase();
            return content.contains(keyword)
                || metadata.contains(keyword)
                || message.id.to_string().contains(keyword);
        }
        true
    });
    messages.sort_by_key(|item| std::cmp::Reverse(item.created_at));

    let total = messages.len() as i64;
    let start = pagination.offset() as usize;
    let page_size = pagination.page_size as usize;
    let items = messages
        .into_iter()
        .skip(start)
        .take(page_size)
        .map(|message| map_admin_message_search_item(message, "message_history"))
        .collect::<Vec<_>>();

    HttpResponse::Ok().json(PagedResponse::new(
        "success".to_string(),
        items,
        pagination.page as i32,
        pagination.page_size as i32,
        total,
    ))
}

/// GET /api/v1/admin/messages/delivery
#[get("/api/v1/admin/messages/delivery")]
pub async fn list_admin_message_delivery(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    query: web::Query<AdminMessageDeliveryQuery>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let pagination = normalize_pagination(query.page, query.page_size);
    let status_filter =
        normalize_optional_text(query.status.clone()).map(|value| value.to_ascii_lowercase());

    if user.tenant_id != uuid::Uuid::nil() {
        let Some(app_id) = query.app_id else {
            let code = ErrorCode::InvalidParams;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg)
                .with_details(json!({
                    "detail": "app_id is required for tenant scoped message delivery",
                }))
                .to_response(code.http_status());
        };

        match tenant_can_access_app_id(messaging_service.get_ref(), user.tenant_id, app_id).await {
            Ok(true) => {}
            Ok(false) => {
                let code = ErrorCode::PermissionDenied;
                let msg = i18n.error(&locale, code.i18n_key());
                return ErrorResponse::new(code, msg)
                    .with_details(json!({
                        "detail": "app_id is not mapped to current tenant",
                    }))
                    .to_response(code.http_status());
            }
            Err(err) => return repository_error_response(&i18n, &locale, err),
        }
    }

    let message_repo = messaging_service
        .repository_manager()
        .database_manager()
        .message_repository();
    let offline_messages = match message_repo.load_all_offline_messages().await {
        Ok(items) => items,
        Err(err) => return repository_error_response(&i18n, &locale, err),
    };

    let config = crate::messaging::offline_handler::OfflineHandlerConfig::default();
    let mut summary = AdminMessageDeliverySummary {
        total: 0,
        pending: 0,
        retry_waiting: 0,
        retry_ready: 0,
        failed: 0,
        expired: 0,
    };
    let mut items = Vec::new();

    for offline in offline_messages {
        if let Some(target_user_id) = query.target_user_id {
            if offline.target_user_id != target_user_id {
                continue;
            }
        }

        let app_id = offline_app_id(&offline);
        if let Some(expected_app_id) = query.app_id {
            if app_id != Some(expected_app_id) {
                continue;
            }
        }

        let status = offline_delivery_status(&offline, &config);
        summary.total += 1;
        match status.as_str() {
            "pending" => summary.pending += 1,
            "retry_waiting" => summary.retry_waiting += 1,
            "retry_ready" => summary.retry_ready += 1,
            "failed" => summary.failed += 1,
            "expired" => summary.expired += 1,
            _ => {}
        }

        if let Some(expected_status) = status_filter.as_deref() {
            if expected_status != status {
                continue;
            }
        }

        items.push(map_admin_message_delivery_item(
            offline, app_id, status, &config,
        ));
    }

    items.sort_by(|left, right| {
        right
            .queued_at_unix
            .cmp(&left.queued_at_unix)
            .then(right.priority.cmp(&left.priority))
            .then(left.id.cmp(&right.id))
    });

    let total = items.len() as i64;
    let start = pagination.offset() as usize;
    let page_size = pagination.page_size as usize;
    let page_items = items
        .into_iter()
        .skip(start)
        .take(page_size)
        .collect::<Vec<_>>();
    let total_pages = ((total as f64) / (pagination.page_size as f64)).ceil() as i32;

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        AdminMessageDeliveryResponse {
            items: page_items,
            pagination: AdminMessageDeliveryPagination {
                page: pagination.page as i32,
                page_size: pagination.page_size as i32,
                total,
                total_pages,
            },
            summary,
        },
    ))
}

/// POST /api/v1/admin/messages/moderation/{message_id}
#[post("/api/v1/admin/messages/moderation/{message_id}")]
// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
pub async fn moderate_admin_message(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    path: web::Path<uuid::Uuid>,
    body: web::Json<AdminMessageModerationBody>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let message_id = path.into_inner();
    let payload = body.into_inner();
    let action = payload.action.trim().to_ascii_lowercase();
    if !matches!(
        action.as_str(),
        "mark_reviewed" | "revoke_requested" | "delete_requested"
    ) {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({
                "detail": "action must be mark_reviewed, revoke_requested or delete_requested",
            }))
            .to_response(code.http_status());
    }
    let reason = payload.reason.trim().to_string();
    if reason.is_empty() {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "reason is required" }))
            .to_response(code.http_status());
    }

    if user.tenant_id != uuid::Uuid::nil() {
        let Some(app_id) = payload.app_id else {
            let code = ErrorCode::InvalidParams;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg)
                .with_details(json!({
                    "detail": "app_id is required for tenant scoped message moderation",
                }))
                .to_response(code.http_status());
        };

        match tenant_can_access_app_id(messaging_service.get_ref(), user.tenant_id, app_id).await {
            Ok(true) => {}
            Ok(false) => {
                let code = ErrorCode::PermissionDenied;
                let msg = i18n.error(&locale, code.i18n_key());
                return ErrorResponse::new(code, msg)
                    .with_details(json!({
                        "detail": "app_id is not mapped to current tenant",
                    }))
                    .to_response(code.http_status());
            }
            Err(err) => return repository_error_response(&i18n, &locale, err),
        }
    }

    let message_repo = messaging_service
        .repository_manager()
        .database_manager()
        .message_repository();
    let message = match message_repo.find_by_id(message_id).await {
        Ok(Some(message)) => message,
        Ok(None) => {
            let code = ErrorCode::ResourceNotFound;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
        Err(err) => return repository_error_response(&i18n, &locale, err),
    };
    if let Some(app_id) = payload.app_id {
        if message.app_id != app_id {
            let code = ErrorCode::PermissionDenied;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg)
                .with_details(json!({ "detail": "message app_id does not match request app_id" }))
                .to_response(code.http_status());
        }
    }

    let report_repo = messaging_service
        .repository_manager()
        .database_manager()
        .report_repository();
    let idempotency_key = match crate::repository::derive_report_idempotency_key(&[
        "admin_message_moderation",
        &user.tenant_id.to_string(),
        &message.app_id.to_string(),
        &user.user_id.to_string(),
        &message_id.to_string(),
        &reason,
        &action,
    ]) {
        Ok(key) => key,
        Err(error) => return repository_error_response(&i18n, &locale, error),
    };
    let report = match report_repo
        .create(NewReportEntity {
            tenant_id: user.tenant_id,
            app_id: message.app_id,
            reporter_user_id: Some(user.user_id),
            idempotency_key,
            target_type: "message".to_string(),
            target_id: Some(message_id.to_string()),
            reason: Some(reason.clone()),
            details: Some(json!({
                "action": action,
                "sender_id": message.sender_id,
                "target_type": message.target_type,
                "target_id": message.target_id,
                "message_type": message.message_type,
                "source": "admin_message_moderation",
            })),
        })
        .await
    {
        Ok(report) => report,
        Err(err) => return repository_error_response(&i18n, &locale, err),
    };

    let mut audit_logged = false;
    if let Some(audit) = audit_manager {
        let audit_action = match action.as_str() {
            "mark_reviewed" => AuditAction::Update,
            "revoke_requested" | "delete_requested" => AuditAction::Delete,
            _ => AuditAction::Other,
        };
        let log = AuditLog::new(
            user.tenant_id,
            user.user_id,
            audit_action,
            "message_moderation".to_string(),
            Some(message_id.to_string()),
        )
        .with_details(json!({
            "action": action,
            "app_id": message.app_id,
            "reason": reason,
            "report_id": report.id,
            "path": req.path(),
            "effect": "audit_and_report_only",
        }));
        audit.log(log).await;
        audit_logged = true;
    }

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        AdminMessageModerationResult {
            action,
            audit_logged,
            message_id,
            report_id: Some(report.id),
            status: "recorded".to_string(),
        },
    ))
}

fn offline_app_id(offline: &crate::messaging::offline_handler::OfflineMessage) -> Option<i64> {
    offline
        .metadata
        .get(OFFLINE_APP_ID_METADATA_KEY)
        .and_then(|value| value.parse::<i64>().ok().filter(|parsed| *parsed > 0))
}

fn offline_delivery_status(
    offline: &crate::messaging::offline_handler::OfflineMessage,
    config: &crate::messaging::offline_handler::OfflineHandlerConfig,
) -> String {
    if offline.is_expired(config.message_expiration) {
        return "expired".to_string();
    }
    if offline.attempts >= config.max_retry_attempts {
        return "failed".to_string();
    }
    if offline.attempts == 0 {
        return "pending".to_string();
    }
    if offline.is_ready_for_retry() {
        "retry_ready".to_string()
    } else {
        "retry_waiting".to_string()
    }
}

fn map_admin_message_delivery_item(
    offline: crate::messaging::offline_handler::OfflineMessage,
    app_id: Option<i64>,
    status: String,
    config: &crate::messaging::offline_handler::OfflineHandlerConfig,
) -> AdminMessageDeliveryItem {
    let queued_at_unix = system_time_to_unix(offline.queued_at);
    let last_attempt_unix = offline.last_attempt.map(system_time_to_unix);
    let next_retry_unix = system_time_to_unix(offline.next_retry);
    let age_seconds = offline.age_seconds();
    let retry_ready = offline.is_ready_for_retry();
    let message = offline.message;

    AdminMessageDeliveryItem {
        id: offline.id,
        message_id: message.id,
        app_id,
        target_user_id: offline.target_user_id,
        sender_id: message.sender,
        target: format!("{:?}", message.target),
        message_type: format!("{:?}", message.message_type),
        content: message.content,
        attempts: offline.attempts,
        max_attempts: config.max_retry_attempts,
        priority: offline.priority,
        requires_confirmation: offline.requires_confirmation,
        status,
        queued_at_unix,
        last_attempt_unix,
        next_retry_unix,
        age_seconds,
        retry_ready,
        metadata: offline.metadata,
    }
}

fn system_time_to_unix(time: std::time::SystemTime) -> i64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

async fn tenant_can_access_app_id(
    messaging_service: &IntegratedMessagingService,
    tenant_id: uuid::Uuid,
    app_id: i64,
) -> Result<bool, RepositoryError> {
    let repository = messaging_service
        .repository_manager()
        .database_manager()
        .tenant_app_mapping_repository();
    let result = repository
        .list(
            TenantAppMappingFilter {
                tenant_id: Some(tenant_id),
                app_id: Some(app_id),
                search: None,
            },
            Pagination::new(1, 1),
        )
        .await?;
    Ok(result.total > 0)
}
