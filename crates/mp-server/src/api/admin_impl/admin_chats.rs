/// GET /api/v1/admin/chats
#[get("/api/v1/admin/chats")]
pub async fn list_admin_chats(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    _user: AuthenticatedUser,
    _permission: Permission,
    query: web::Query<AdminChatQuery>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let pagination = normalize_pagination(query.page, query.page_size);
    let filter = ChatFilter {
        chat_type: query.chat_type,
        creator_id: query.creator_id,
    };
    let q = query.q.clone().unwrap_or_default();

    let chat_repo = messaging_service
        .repository_manager()
        .database_manager()
        .chat_repository();
    match chat_repo.search(&q, filter, pagination).await {
        Ok(result) => HttpResponse::Ok().json(PagedResponse::new(
            "success".to_string(),
            result
                .items
                .into_iter()
                .map(map_admin_chat)
                .collect::<Vec<_>>(),
            result.page as i32,
            result.page_size as i32,
            result.total,
        )),
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}

/// GET /api/v1/admin/chats/{id}
#[get("/api/v1/admin/chats/{id}")]
pub async fn get_admin_chat(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    _user: AuthenticatedUser,
    _permission: Permission,
    path: web::Path<i64>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let id = path.into_inner();
    let chat_repo = messaging_service
        .repository_manager()
        .database_manager()
        .chat_repository();

    match chat_repo.find_by_id(id).await {
        Ok(Some(chat)) => HttpResponse::Ok().json(SuccessResponse::with_data(
            "success".to_string(),
            map_admin_chat(chat),
        )),
        Ok(None) => {
            let code = ErrorCode::ResourceNotFound;
            let msg = i18n.error(&locale, code.i18n_key());
            ErrorResponse::new(code, msg).to_response(code.http_status())
        }
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}

/// GET /api/v1/admin/chats/{id}/participants
#[get("/api/v1/admin/chats/{id}/participants")]
pub async fn list_admin_chat_participants(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    _user: AuthenticatedUser,
    _permission: Permission,
    path: web::Path<i64>,
    query: web::Query<AdminChannelMemberQuery>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let chat_id = path.into_inner();
    let pagination = normalize_pagination(query.page, query.page_size);
    let participant_repo = messaging_service
        .repository_manager()
        .database_manager()
        .chat_participant_repository();

    match participant_repo.list_by_chat(chat_id, pagination).await {
        Ok(result) => HttpResponse::Ok().json(PagedResponse::new(
            "success".to_string(),
            result
                .items
                .into_iter()
                .map(map_admin_chat_participant)
                .collect::<Vec<_>>(),
            result.page as i32,
            result.page_size as i32,
            result.total,
        )),
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}

/// POST /api/v1/admin/chats
#[post("/api/v1/admin/chats")]
pub async fn create_admin_chat(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    body: web::Json<AdminChatCreateBody>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let payload = body.into_inner();
    let title = payload.title.trim().to_string();
    if title.is_empty() {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "chat title is required" }))
            .to_response(code.http_status());
    }
    if payload.creator_id <= 0 {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "creator_id must be positive" }))
            .to_response(code.http_status());
    }
    let max_participants = payload.max_participants.unwrap_or(200);
    if !(2..=200).contains(&max_participants) {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "max_participants must be between 2 and 200" }))
            .to_response(code.http_status());
    }

    let chat_repo = messaging_service
        .repository_manager()
        .database_manager()
        .chat_repository();
    let participant_repo = messaging_service
        .repository_manager()
        .database_manager()
        .chat_participant_repository();

    let new_chat = NewChatEntity {
        title,
        chat_type: payload.chat_type.unwrap_or(ChatType::Private),
        creator_id: payload.creator_id,
        max_participants,
        about: normalize_optional_text(payload.about),
    };

    let created_chat = match chat_repo.create(new_chat).await {
        Ok(chat) => chat,
        Err(err) => return repository_error_response(&i18n, &locale, err),
    };

    let mut member_set = HashSet::new();
    member_set.insert(payload.creator_id);
    if let Some(member_ids) = payload.member_ids {
        for user_id in member_ids {
            if user_id > 0 {
                member_set.insert(user_id);
            }
        }
    }

    for user_id in member_set {
        let role = if user_id == payload.creator_id {
            ParticipantRole::Creator
        } else {
            ParticipantRole::Member
        };
        let participant = NewChatParticipantEntity {
            chat_id: created_chat.id,
            user_id,
            role,
            inviter_id: if user_id == payload.creator_id {
                None
            } else {
                Some(payload.creator_id)
            },
        };
        match participant_repo.add(participant).await {
            Ok(_) => {
                if let Err(err) = chat_repo.update_participant_count(created_chat.id, 1).await {
                    return repository_error_response(&i18n, &locale, err);
                }
            }
            Err(RepositoryError::AlreadyExists(_)) => {}
            Err(err) => return repository_error_response(&i18n, &locale, err),
        }
    }

    let final_chat = match chat_repo.find_by_id(created_chat.id).await {
        Ok(Some(chat)) => chat,
        Ok(None) => created_chat.clone(),
        Err(_) => created_chat.clone(),
    };

    if let Some(audit) = audit_manager {
        audit
            .log_create(
                user.tenant_id,
                user.user_id,
                "chat",
                &final_chat.id.to_string(),
                json!({
                    "path": req.path(),
                    "title": final_chat.title,
                    "chat_type": final_chat.chat_type.to_string(),
                    "creator_id": final_chat.creator_id,
                    "participant_count": final_chat.participant_count,
                    "max_participants": final_chat.max_participants,
                }),
            )
            .await;
    }

    HttpResponse::Created().json(SuccessResponse::with_data(
        "success".to_string(),
        map_admin_chat(final_chat),
    ))
}

/// PUT /api/v1/admin/chats/{id}
#[put("/api/v1/admin/chats/{id}")]
// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
pub async fn update_admin_chat(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    path: web::Path<i64>,
    body: web::Json<AdminChatUpdateBody>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let id = path.into_inner();
    let payload = body.into_inner();
    let update = UpdateChatEntity {
        title: normalize_optional_text(payload.title),
        photo_id: normalize_optional_text(payload.photo_id),
        about: normalize_optional_text(payload.about),
        admin_rights_default: payload.admin_rights_default,
        banned_rights_default: payload.banned_rights_default,
    };

    let chat_repo = messaging_service
        .repository_manager()
        .database_manager()
        .chat_repository();
    match chat_repo.update(id, update).await {
        Ok(chat) => {
            if let Some(audit) = audit_manager {
                audit
                    .log_update(
                        user.tenant_id,
                        user.user_id,
                        "chat",
                        &chat.id.to_string(),
                        json!({
                            "path": req.path(),
                            "title": chat.title,
                            "about": chat.about,
                            "photo_id": chat.photo_id,
                            "admin_rights_default": chat.admin_rights_default,
                            "banned_rights_default": chat.banned_rights_default,
                        }),
                    )
                    .await;
            }
            HttpResponse::Ok().json(SuccessResponse::with_data(
                "success".to_string(),
                map_admin_chat(chat),
            ))
        }
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}

/// DELETE /api/v1/admin/chats/{id}
#[delete("/api/v1/admin/chats/{id}")]
pub async fn delete_admin_chat(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    path: web::Path<i64>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let id = path.into_inner();
    let chat_repo = messaging_service
        .repository_manager()
        .database_manager()
        .chat_repository();

    let existing_chat = match chat_repo.find_by_id(id).await {
        Ok(Some(chat)) => chat,
        Ok(None) => {
            let code = ErrorCode::ResourceNotFound;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
        Err(err) => return repository_error_response(&i18n, &locale, err),
    };

    match chat_repo.soft_delete(id).await {
        Ok(()) => {
            if let Some(audit) = audit_manager {
                audit
                    .log_delete(user.tenant_id, user.user_id, "chat", &id.to_string())
                    .await;
                audit
                    .log_update(
                        user.tenant_id,
                        user.user_id,
                        "chat",
                        &format!("{}:delete", id),
                        json!({
                            "path": req.path(),
                            "action": "delete",
                            "chat_id": id,
                            "title": existing_chat.title,
                            "chat_type": existing_chat.chat_type.to_string(),
                        }),
                    )
                    .await;
            }
            HttpResponse::Ok().json(SuccessResponse::<()>::ok("success".to_string()))
        }
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}
