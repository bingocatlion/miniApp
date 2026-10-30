use async_trait::async_trait;
use chrono::{Duration, Utc};
use mp_server::repository::{
    AuthRefreshSessionEntity, AuthRefreshSessionFilter, AuthRefreshSessionRepository,
    AuthSessionScope, NewAuthRefreshSessionEntity, Pagination, RepositoryError,
};
use std::collections::BTreeMap;
use std::sync::Mutex;

#[derive(Default)]
struct MemoryRefreshSessionRepository {
    sessions: Mutex<BTreeMap<String, AuthRefreshSessionEntity>>,
}

#[async_trait]
impl AuthRefreshSessionRepository for MemoryRefreshSessionRepository {
    async fn upsert(
        &self,
        session: NewAuthRefreshSessionEntity,
    ) -> Result<AuthRefreshSessionEntity, RepositoryError> {
        let mut sessions = self.sessions.lock().unwrap();
        let now = Utc::now();
        let created_at = sessions
            .get(&session.token_hash)
            .map(|existing| existing.created_at)
            .unwrap_or(now);
        let entity = AuthRefreshSessionEntity {
            tenant_id: session.tenant_id,
            app_id: session.app_id,
            user_id: session.user_id,
            device_id: session.device_id,
            protocol_session_id: session.protocol_session_id,
            auth_session_id: session.auth_session_id,
            token_hash: session.token_hash,
            token_prefix: session.token_prefix,
            user_agent: session.user_agent,
            platform_id: session.platform_id,
            ip: session.ip,
            created_at,
            last_seen_at: now,
            expires_at: session.expires_at,
            revoked_at: None,
        };
        sessions.insert(entity.token_hash.clone(), entity.clone());
        Ok(entity)
    }

    async fn touch(&self, token_hash: &str) -> Result<bool, RepositoryError> {
        let mut sessions = self.sessions.lock().unwrap();
        let Some(session) = sessions.get_mut(token_hash) else {
            return Ok(false);
        };
        if session.revoked_at.is_some() {
            return Ok(false);
        }
        session.last_seen_at = Utc::now();
        Ok(true)
    }

    async fn revoke_by_hash(&self, token_hash: &str) -> Result<bool, RepositoryError> {
        let mut sessions = self.sessions.lock().unwrap();
        let Some(session) = sessions.get_mut(token_hash) else {
            return Ok(false);
        };
        if session.revoked_at.is_none() {
            session.revoked_at = Some(Utc::now());
        }
        Ok(true)
    }

    async fn revoke_for_user(&self, user_id: i64) -> Result<usize, RepositoryError> {
        let mut revoked = 0usize;
        let mut sessions = self.sessions.lock().unwrap();
        for session in sessions
            .values_mut()
            .filter(|session| session.user_id == user_id)
        {
            if session.revoked_at.is_none() {
                session.revoked_at = Some(Utc::now());
                revoked += 1;
            }
        }
        Ok(revoked)
    }

    async fn find_active_by_scope(
        &self,
        scope: &AuthSessionScope,
    ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        let sessions = self.sessions.lock().unwrap();
        let now = Utc::now();
        Ok(sessions
            .values()
            .find(|session| {
                session.tenant_id == scope.tenant_id
                    && session.app_id == scope.app_id
                    && session.user_id == scope.user_id
                    && session.device_id == scope.device_id
                    && session.protocol_session_id == scope.protocol_session_id
                    && session.auth_session_id == scope.auth_session_id
                    && session.revoked_at.is_none()
                    && session.expires_at > now
            })
            .cloned())
    }

    async fn validate_active(&self, scope: &AuthSessionScope) -> Result<bool, RepositoryError> {
        Ok(self.find_active_by_scope(scope).await?.is_some())
    }

    async fn revoke_current_session(
        &self,
        scope: &AuthSessionScope,
        _reason: &str,
    ) -> Result<bool, RepositoryError> {
        scope.validate().map_err(RepositoryError::Validation)?;
        let mut sessions = self.sessions.lock().unwrap();
        let now = Utc::now();
        let Some(session) = sessions.values_mut().find(|session| {
            session.tenant_id == scope.tenant_id
                && session.app_id == scope.app_id
                && session.user_id == scope.user_id
                && session.device_id == scope.device_id
                && session.protocol_session_id == scope.protocol_session_id
                && session.auth_session_id == scope.auth_session_id
        }) else {
            return Ok(false);
        };
        if session.revoked_at.is_some() || session.expires_at <= now {
            return Ok(false);
        }
        session.revoked_at = Some(now);
        Ok(true)
    }

    async fn get_by_token_prefix(
        &self,
        token_prefix: &str,
    ) -> Result<Option<AuthRefreshSessionEntity>, RepositoryError> {
        let sessions = self.sessions.lock().unwrap();
        let mut matches = sessions
            .values()
            .filter(|session| session.token_prefix == token_prefix)
            .cloned();
        let first = matches.next();
        if matches.next().is_some() {
            return Err(RepositoryError::Query(
                "refresh session identifier is ambiguous".to_string(),
            ));
        }
        Ok(first)
    }

    async fn list(
        &self,
        filter: AuthRefreshSessionFilter,
        pagination: Pagination,
    ) -> Result<mp_server::repository::PagedResult<AuthRefreshSessionEntity>, RepositoryError> {
        let sessions = self.sessions.lock().unwrap();
        let mut items: Vec<_> = sessions
            .values()
            .filter(|session| {
                filter
                    .app_id
                    .map_or(true, |app_id| session.app_id == app_id)
            })
            .filter(|session| {
                filter
                    .tenant_id
                    .map_or(true, |tenant_id| session.tenant_id == tenant_id)
            })
            .filter(|session| {
                filter
                    .device_id
                    .map_or(true, |device_id| session.device_id == device_id)
            })
            .filter(|session| {
                filter
                    .user_id
                    .map_or(true, |user_id| session.user_id == user_id)
            })
            .filter(|session| {
                filter
                    .revoked
                    .map_or(true, |revoked| session.revoked_at.is_some() == revoked)
            })
            .cloned()
            .collect();
        items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        let total = items.len() as i64;
        let items = items
            .into_iter()
            .skip(pagination.offset() as usize)
            .take(pagination.page_size as usize)
            .collect();
        Ok(mp_server::repository::PagedResult::new(
            items,
            total,
            &pagination,
        ))
    }
}

#[tokio::test]
async fn refresh_session_repository_contract_covers_lifecycle() {
    let repo = MemoryRefreshSessionRepository::default();
    let expires_at = Utc::now() + Duration::days(7);
    let tenant_id = uuid::Uuid::new_v4();

    let created = repo
        .upsert(NewAuthRefreshSessionEntity {
            tenant_id,
            app_id: 101,
            user_id: 42,
            device_id: 202,
            protocol_session_id: 303,
            auth_session_id: uuid::Uuid::new_v4(),
            token_hash: "hash-one".to_string(),
            token_prefix: "prefix-one".to_string(),
            user_agent: Some("desktop".to_string()),
            platform_id: Some("web-admin".to_string()),
            ip: Some("127.0.0.1".to_string()),
            expires_at,
        })
        .await
        .unwrap();

    assert_eq!(created.tenant_id, tenant_id);
    assert_eq!(created.user_id, 42);
    assert_eq!(created.app_id, 101);
    assert_eq!(created.device_id, 202);
    assert_eq!(created.token_prefix, "prefix-one");
    assert!(created.revoked_at.is_none());
    assert!(repo.touch("hash-one").await.unwrap());
    assert!(!repo.touch("missing").await.unwrap());

    let found = repo
        .get_by_token_prefix("prefix-one")
        .await
        .unwrap()
        .expect("session exists");
    assert_eq!(found.token_hash, "hash-one");

    let active = repo
        .list(
            AuthRefreshSessionFilter {
                tenant_id: Some(tenant_id),
                app_id: Some(101),
                user_id: Some(42),
                device_id: Some(202),
                revoked: Some(false),
                active: None,
            },
            Pagination::new(1, 20),
        )
        .await
        .unwrap();
    assert_eq!(active.total, 1);

    assert!(repo.revoke_by_hash("hash-one").await.unwrap());
    assert!(!repo.touch("hash-one").await.unwrap());
    assert_eq!(repo.revoke_for_user(42).await.unwrap(), 0);

    let revoked = repo
        .list(
            AuthRefreshSessionFilter {
                tenant_id: Some(tenant_id),
                app_id: Some(101),
                user_id: Some(42),
                device_id: Some(202),
                revoked: Some(true),
                active: None,
            },
            Pagination::new(1, 20),
        )
        .await
        .unwrap();
    assert_eq!(revoked.total, 1);
}

#[tokio::test]
async fn current_session_revoke_is_scope_exact_and_idempotent() {
    let repo = MemoryRefreshSessionRepository::default();
    let tenant_id = uuid::Uuid::new_v4();
    let auth_session_id = uuid::Uuid::new_v4();
    let expires_at = Utc::now() + Duration::days(7);

    for (token_hash, app_id, device_id, protocol_session_id, session_id) in [
        ("app-a-device-a", 11, 21, 31, auth_session_id),
        ("app-a-device-b", 11, 22, 32, uuid::Uuid::new_v4()),
        ("app-b-device-a", 12, 21, 33, uuid::Uuid::new_v4()),
    ] {
        repo.upsert(NewAuthRefreshSessionEntity {
            tenant_id,
            app_id,
            user_id: 42,
            device_id,
            protocol_session_id,
            auth_session_id: session_id,
            token_hash: token_hash.to_string(),
            token_prefix: token_hash.to_string(),
            user_agent: None,
            platform_id: None,
            ip: None,
            expires_at,
        })
        .await
        .unwrap();
    }

    let target = AuthSessionScope {
        tenant_id,
        app_id: 11,
        user_id: 42,
        device_id: 21,
        protocol_session_id: 31,
        auth_session_id,
    };
    assert!(repo.validate_active(&target).await.unwrap());
    assert!(repo
        .revoke_current_session(&target, "user_logout")
        .await
        .unwrap());
    assert!(!repo.validate_active(&target).await.unwrap());
    assert!(!repo
        .revoke_current_session(&target, "user_logout")
        .await
        .unwrap());

    let sibling_device = AuthSessionScope {
        tenant_id,
        app_id: 11,
        user_id: 42,
        device_id: 22,
        protocol_session_id: 32,
        auth_session_id: repo
            .get_by_token_prefix("app-a-device-b")
            .await
            .unwrap()
            .unwrap()
            .auth_session_id,
    };
    assert!(repo.validate_active(&sibling_device).await.unwrap());
}
