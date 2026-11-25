const API_PROTO_SOURCE: &str = include_str!("../../../../mp-im-protocol/proto/api.proto");

/// GET /api/v1/admin/protocol/updates
#[get("/api/v1/admin/protocol/updates")]
pub async fn get_admin_updates_diagnostic_state(
    req: HttpRequest,
    messaging_service: Option<web::Data<Arc<IntegratedMessagingService>>>,
    injected_updates_manager: Option<web::Data<Arc<UpdatesManager>>>,
    i18n: web::Data<I18n>,
    _user: AuthenticatedUser,
    _permission: Permission,
    query: web::Query<AdminUpdatesDiagnosticQuery>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let Some(updates_manager) = injected_updates_manager
        .as_ref()
        .map(|manager| Arc::clone(manager.get_ref()))
        .or_else(|| {
            messaging_service
                .as_ref()
                .map(|service| Arc::clone(service.updates_manager()))
        })
    else {
        let code = ErrorCode::General;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "updates manager is not configured" }))
            .to_response(code.http_status());
    };
    let backend_selection = updates_manager.backend_selection();
    let cleanup_limit = query.cleanup_limit.unwrap_or(20).clamp(1, 100);
    let pending_queue = updates_manager
        .pending_cleanup_tasks(cleanup_limit)
        .into_iter()
        .map(cleanup_task_diagnostic)
        .collect::<Vec<_>>();
    #[cfg(feature = "mq-nats")]
    let mq_backlog = updates_manager
        .mq_backlog_snapshot()
        .await
        .map(AdminUpdatesMqBacklogDiagnostic::from);
    #[cfg(not(feature = "mq-nats"))]
    let mq_backlog = None;
    let backend = AdminUpdatesBackendDiagnostic {
        storage: format!("{:?}", backend_selection.storage),
        event_bus: format!("{:?}", backend_selection.event_bus),
        counter_mode: format!("{:?}", backend_selection.counter_mode),
        counter_runtime: format!("{:?}", backend_selection.counter_runtime),
        seq_queue_runtime: format!("{:?}", backend_selection.seq_queue_runtime),
        redis_seq_queue_enabled: backend_selection.redis_seq_queue_enabled,
        async_write_enabled: backend_selection.async_write_enabled,
        memory_storage_instantiated: updates_manager.has_memory_storage(),
        basu_instantiated: updates_manager.basu_event_bus().is_some(),
        basu_pending_events: updates_manager
            .basu_event_bus()
            .map(|bus| bus.pending_len())
            .unwrap_or(0),
        mq_backlog,
    };

    let mut gaps = Vec::new();
    let state = match (query.app_id, query.user_id) {
        (Some(app_id), Some(user_id)) if app_id > 0 && user_id > 0 => {
            let device_id = query.device_id.unwrap_or(0).max(0);
            let state = updates_manager.compute_get_state(app_id, user_id, device_id);
            let confirmed_qts = updates_manager.current_confirmed_qts_for_app_user(app_id, user_id);
            if state.pts == 0 && state.qts == 0 && state.seq == 0 {
                gaps.push("selected scope has no allocated updates state".to_string());
            }
            Some(AdminUpdatesStateDiagnostic {
                app_id,
                user_id,
                device_id,
                pts: state.pts,
                qts: state.qts,
                seq: state.seq,
                date: state.date,
                confirmed_qts,
            })
        }
        (None, None) => None,
        _ => {
            let code = ErrorCode::InvalidParams;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg)
                .with_details(json!({ "detail": "app_id and user_id must be provided together" }))
                .to_response(code.http_status());
        }
    };

    let difference = match &state {
        Some(state) => {
            let request = im_protocol::protocol::UpdatesGetDifferenceRequest {
                pts: query.pts.unwrap_or(0),
                pts_limit: query.pts_limit,
                pts_total_limit: None,
                date: query.date.unwrap_or(0),
                qts: query.qts.unwrap_or(0),
                qts_limit: query.qts_limit,
                ..Default::default()
            };
            match updates_manager.compute_get_difference(
                state.app_id,
                state.user_id,
                state.device_id,
                &request,
            ) {
                Ok(value) => Some(updates_difference_diagnostic(&request, value)),
                Err(err) => {
                    gaps.push(format!("difference computation failed: {err}"));
                    None
                }
            }
        }
        None => None,
    };

    let response = AdminUpdatesDiagnosticState {
        app_id: query.app_id,
        user_id: query.user_id,
        device_id: query.device_id,
        state,
        backend,
        difference,
        pending_queue,
        gaps,
    };

    HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), response))
}

/// GET /api/v1/admin/protocol/methods
#[get("/api/v1/admin/protocol/methods")]
pub async fn list_admin_protocol_methods(
    _req: HttpRequest,
    _i18n: web::Data<I18n>,
    _user: AuthenticatedUser,
    _permission: Permission,
    query: web::Query<AdminProtocolMethodQuery>,
) -> HttpResponse {
    let pagination = normalize_pagination(query.page, query.page_size);
    let domain_filter =
        normalize_optional_text(query.domain.clone()).map(|value| value.to_ascii_lowercase());
    let keyword = normalize_optional_text(query.q.clone()).map(|value| value.to_ascii_lowercase());

    let mut methods = parse_api_method_catalog();
    if let Some(domain) = domain_filter.as_deref() {
        methods.retain(|item| item.domain.eq_ignore_ascii_case(domain));
    }
    if let Some(keyword) = keyword.as_deref() {
        methods.retain(|item| {
            item.name.to_ascii_lowercase().contains(keyword)
                || item.domain.to_ascii_lowercase().contains(keyword)
                || item
                    .request_type
                    .as_deref()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .contains(keyword)
                || item
                    .response_type
                    .as_deref()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .contains(keyword)
                || item.method_id.to_string().contains(keyword)
        });
    }

    let domains = protocol_method_domains(&methods);
    let total = methods.len();
    let start = pagination.offset() as usize;
    let page_size = pagination.page_size as usize;
    let page_items = methods
        .into_iter()
        .skip(start)
        .take(page_size)
        .collect::<Vec<_>>();

    let catalog = AdminProtocolMethodCatalog {
        domains,
        methods: page_items,
        total,
    };

    HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), catalog))
}

fn parse_api_method_catalog() -> Vec<AdminProtocolMethodItem> {
    let mut items = Vec::new();
    for line in API_PROTO_SOURCE.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("API_") || !trimmed.contains('=') {
            continue;
        }
        let Some((enum_name, rest)) = trimmed.split_once('=') else {
            continue;
        };
        let Some((id_part, comment_part)) = rest.split_once(';') else {
            continue;
        };
        let Ok(method_id) = id_part.trim().parse::<i32>() else {
            continue;
        };
        let comment = comment_part
            .split_once("//")
            .map(|(_, value)| value.trim())
            .unwrap_or_default();
        let Some(method_name) = extract_protocol_method_name(enum_name.trim(), comment) else {
            continue;
        };
        let domain = method_name
            .split_once('.')
            .map(|(domain, _)| domain.to_string())
            .unwrap_or_else(|| enum_name_domain(enum_name.trim()));
        items.push(AdminProtocolMethodItem {
            domain,
            method_id,
            request_type: Some(method_name_to_type_name(&method_name, "Request")),
            response_type: Some(method_name_to_type_name(&method_name, "Response")),
            name: method_name,
        });
    }
    items.sort_by(|left, right| {
        left.domain
            .cmp(&right.domain)
            .then(left.name.cmp(&right.name))
            .then(left.method_id.cmp(&right.method_id))
    });
    items
}

fn extract_protocol_method_name(enum_name: &str, comment: &str) -> Option<String> {
    for token in comment.split_whitespace() {
        let candidate = token
            .trim_matches(|ch: char| matches!(ch, ',' | ';' | '(' | ')' | '[' | ']' | '，' | '。'));
        if candidate.contains('.')
            && candidate
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '_')
        {
            return Some(candidate.to_string());
        }
    }

    let domain = enum_name_domain(enum_name);
    if domain.is_empty() {
        None
    } else {
        Some(format!(
            "{}.{}",
            domain,
            enum_name_leaf(enum_name).to_ascii_lowercase()
        ))
    }
}

fn enum_name_domain(enum_name: &str) -> String {
    let normalized = enum_name.trim_start_matches("API_");
    normalized
        .split('_')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn enum_name_leaf(enum_name: &str) -> String {
    enum_name
        .trim_start_matches("API_")
        .split('_')
        .skip(1)
        .collect::<Vec<_>>()
        .join("_")
}

fn method_name_to_type_name(method_name: &str, suffix: &str) -> String {
    let mut output = String::new();
    for part in method_name.split(['.', '_']) {
        if part.is_empty() {
            continue;
        }
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            output.extend(first.to_uppercase());
            output.push_str(chars.as_str());
        }
    }
    output.push_str(suffix);
    output
}

fn protocol_method_domains(methods: &[AdminProtocolMethodItem]) -> Vec<AdminProtocolMethodDomain> {
    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    for method in methods {
        *counts.entry(method.domain.clone()).or_insert(0) += 1;
    }
    counts
        .into_iter()
        .map(|(name, count)| AdminProtocolMethodDomain { count, name })
        .collect()
}

fn updates_difference_diagnostic(
    request: &im_protocol::protocol::UpdatesGetDifferenceRequest,
    difference: im_protocol::protocol::UpdatesDifference,
) -> AdminUpdatesDifferenceDiagnostic {
    use im_protocol::protocol::updates_difference;

    let mut updates_count = 0;
    let mut users_count = 0;
    let mut chats_count = 0;
    let mut has_gap_or_too_long = false;
    let kind = match difference.kind {
        Some(updates_difference::Kind::UpdatesDifferenceEmpty(_)) => "empty".to_string(),
        Some(updates_difference::Kind::UpdatesDifference(value)) => {
            updates_count = value
                .new_messages
                .len()
                .saturating_add(value.new_encrypted_messages.len())
                .saturating_add(value.other_updates.len());
            users_count = value.users.len();
            chats_count = value.chats.len();
            "difference".to_string()
        }
        Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
            updates_count = value
                .new_messages
                .len()
                .saturating_add(value.new_encrypted_messages.len())
                .saturating_add(value.other_updates.len());
            users_count = value.users.len();
            chats_count = value.chats.len();
            "slice".to_string()
        }
        Some(updates_difference::Kind::UpdatesDifferenceTooLong(_)) => {
            has_gap_or_too_long = true;
            "too_long".to_string()
        }
        None => {
            has_gap_or_too_long = true;
            "missing_kind".to_string()
        }
    };

    AdminUpdatesDifferenceDiagnostic {
        kind,
        requested_pts: request.pts,
        requested_qts: request.qts,
        requested_date: request.date,
        pts_limit: request.pts_limit,
        qts_limit: request.qts_limit,
        updates_count,
        users_count,
        chats_count,
        has_gap_or_too_long,
    }
}

fn cleanup_task_diagnostic(
    task: crate::updates::types::CleanupTask,
) -> AdminUpdatesCleanupTaskDiagnostic {
    AdminUpdatesCleanupTaskDiagnostic {
        id: task.id,
        partition: update_partition_key_name(task.partition),
        task_type: format!("{:?}", task.task_type),
        status: format!("{:?}", task.status),
        shard_id: task.shard_id,
        retry_count: task.retry_count,
        created_at: task.created_at,
        scheduled_at: task.scheduled_at,
        started_at: task.started_at,
        completed_at: task.completed_at,
        error_message: task.error_message,
    }
}

fn update_partition_key_name(partition: crate::updates::types::UpdatePartitionKey) -> String {
    match partition {
        crate::updates::types::UpdatePartitionKey::User { app_id, user_id } => {
            format!("user:{app_id}:{user_id}")
        }
        crate::updates::types::UpdatePartitionKey::Channel { app_id, channel_id } => {
            format!("channel:{app_id}:{channel_id}")
        }
        crate::updates::types::UpdatePartitionKey::Supergroup {
            app_id,
            supergroup_id,
        } => format!("supergroup:{app_id}:{supergroup_id}"),
        crate::updates::types::UpdatePartitionKey::Device {
            app_id,
            user_id,
            device_id,
        } => format!("device:{app_id}:{user_id}:{device_id}"),
    }
}
