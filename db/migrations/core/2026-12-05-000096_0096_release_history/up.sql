-- Support organization-scoped, deterministic release history and event paging.
CREATE INDEX ix_release_app_history ON mp_release.release (tenant_id, miniapp_id, created_at DESC, id DESC);
CREATE INDEX ix_release_event_app_history ON mp_release.release_event (tenant_id, miniapp_id, created_at DESC, id DESC);
