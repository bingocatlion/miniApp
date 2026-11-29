# 上游 backend 测试盘点（f2 任务 1.1）

来源：`agent-code-platform/crates/backend/tests/`（119 个文件，含 `common/`、`support/` 辅助文件）。
依据：[backend-copy-plan §6](../detailed-design/migration/backend-copy-plan.md#6-tests-处置)；§6 未点名的文件按 §2 源码处置补充并在备注说明。
校验：`node scripts/migrate/test-inventory-check.mjs`（每个上游文件恰好出现一次；类别只能取下列五类）。

| 类别 | 含义 | 文件数 |
|---|---|---|
| keep | 原样迁入，默认 feature 下运行 | 37 |
| gate-im | 迁入，`[[test]] required-features = ["im"]` | 41 |
| gate-scylla | 迁入，需 `scylla`（IM 相关同时需 `im`） | 14 |
| delete | 不迁入 | 10 |
| required-features | 迁入，需非默认 feature（`mq-nats` / `search-typesense` / `otel` / `im`） | 17 |

## 清单

| 文件 | 类别 | features | 备注 |
|---|---|---|---|
| `admin_analytics_contract_test.rs` | keep |  |  |
| `admin_bot_account_repository_postgres_contract_test.rs` | delete |  | 社交 / bot |
| `admin_bot_account_scylla_test.rs` | delete |  | bot |
| `admin_device_token_repository_contract_test.rs` | gate-im | im |  |
| `app_id_scope_static_contract_test.rs` | keep |  |  |
| `auth_refresh_session_repository_postgres_contract_test.rs` | keep |  | P0 必绿 |
| `auth_refresh_session_scylla_test.rs` | gate-scylla | scylla |  |
| `auth_session_outbox_native_architecture_contract_test.rs` | keep |  | P0 必绿 |
| `auth_session_outbox_nats_runner_contract_test.rs` | required-features | mq-nats |  |
| `auth_session_outbox_postgres_contract_test.rs` | keep |  | P0 必绿 |
| `auth_session_outbox_postgres_failure_contract_test.rs` | keep |  | P0 必绿 |
| `auth_session_outbox_postgres_nats_two_node_contract_test.rs` | required-features | mq-nats |  |
| `auth_session_outbox_scylla_architecture_contract_test.rs` | gate-scylla | scylla |  |
| `auth_session_outbox_scylla_contract_test.rs` | gate-scylla | scylla |  |
| `auth_session_outbox_scylla_failure_contract_test.rs` | gate-scylla | scylla |  |
| `authorization_policy_cluster_invalidation_contract_test.rs` | gate-im | im |  |
| `authorization_policy_event_nats_two_node_contract_test.rs` | gate-im | im |  |
| `authorization_policy_event_outbox_dispatcher_contract_test.rs` | gate-im | im |  |
| `authorization_policy_event_outbox_factory_postgres_contract_test.rs` | gate-im | im |  |
| `authorization_policy_expiry_dispatcher_contract_test.rs` | gate-im | im |  |
| `authorization_policy_repository_postgres_contract_test.rs` | gate-im | im |  |
| `authorization_policy_repository_scylla_contract_test.rs` | gate-scylla | scylla, im |  |
| `business_alert_live_script_contract_test.rs` | keep |  |  |
| `cache_integration_test.rs` | keep |  |  |
| `casbin_integration_test.rs` | keep |  |  |
| `channel_participant_repository_postgres_contract_test.rs` | delete |  | 社交 / bot |
| `channel_repository_postgres_contract_test.rs` | delete |  | 社交 / bot |
| `chat_participant_repository_postgres_contract_test.rs` | delete |  | 社交 / bot |
| `chat_repository_app_scope_contract_test.rs` | delete |  | 社交 / bot |
| `common/dialog_repository_contract.rs` | gate-im | im | modify：dialog 契约共享代码 |
| `common/mod.rs` | keep |  | modify：`dialog_repository_contract` 模块声明加 `#[cfg(feature = "im")]` |
| `contact_repository_postgres_contract_test.rs` | delete |  | 社交 / bot |
| `db_connection_test.rs` | keep |  |  |
| `db_observability_runtime_test.rs` | keep |  | §6 未列，按 §2 `observability` keep 补充 |
| `device_profile_repository_postgres_contract_test.rs` | gate-im | im | §6 未列，按 §2 `diesel_impl/device_profile` gate im 补充 |
| `device_profile_repository_scylla_contract_test.rs` | gate-scylla | scylla, im |  |
| `device_token_endpoint_outbox_postgres_nats_contract_test.rs` | gate-im | im |  |
| `device_token_endpoint_repository_factory_contract_test.rs` | gate-im | im |  |
| `device_token_endpoint_repository_postgres_contract_test.rs` | gate-im | im |  |
| `device_token_endpoint_repository_scylla_contract_test.rs` | gate-scylla | scylla, im |  |
| `device_token_endpoint_sql_schema_contract_test.rs` | gate-im | im |  |
| `device_token_repository_factory_contract_test.rs` | gate-im | im |  |
| `dialog_repository_postgres_contract_test.rs` | gate-im | im |  |
| `dialog_repository_scylla_contract_test.rs` | gate-scylla | scylla, im |  |
| `diesel_like_escape_contract_test.rs` | keep |  |  |
| `document_repository_postgres_contract_test.rs` | gate-im | im | 任务 6.15：`documents` 在 `ab_im`（ADR-0007） |
| `embedding_provider_test.rs` | required-features | search-typesense | 上游已有 |
| `external_push_native_repository_contract_test.rs` | gate-im | im |  |
| `file_api_abort_regression_test.rs` | keep |  |  |
| `file_id_structure_test.rs` | keep |  |  |
| `file_media_metadata_contract_test.rs` | keep |  |  |
| `file_repository_postgres_contract_test.rs` | keep |  | P0 必绿 |
| `file_storage_integration_test.rs` | keep |  |  |
| `file_v5_protocol_rpc_test.rs` | gate-im | im |  |
| `forum_topic_repository_postgres_contract_test.rs` | delete |  | 社交 / bot |
| `grafana_dashboard_drilldown_contract_test.rs` | keep |  |  |
| `im_alignment_repository_postgres_contract_test.rs` | gate-im | im |  |
| `im_message_visibility_scylla_contract_test.rs` | gate-scylla | scylla, im |  |
| `im_send_atomic_postgres_test.rs` | gate-im | im |  |
| `im_send_media_channel_postgres_test.rs` | gate-im | im |  |
| `im_tenant_scope_postgres_contract_test.rs` | gate-im | im |  |
| `menu_repository_postgres_contract_test.rs` | keep |  | P0 必绿 |
| `messages_received_queue_handler_test.rs` | gate-im | im |  |
| `minimal_property_tests.rs` | keep |  |  |
| `moderation_report_outbox_postgres_nats_two_node_contract_test.rs` | gate-im | im |  |
| `monitoring_endpoint_test.rs` | keep |  |  |
| `mq_integration_test.rs` | keep |  |  |
| `observability_alert_fixture_contract_test.rs` | keep |  |  |
| `otel_tempo_business_trace_acceptance_test.rs` | required-features | otel |  |
| `otel_tempo_trace_acceptance_test.rs` | required-features | otel |  |
| `p2p_call_handler_test.rs` | required-features | im | ADR-0001：上游 `p2p` feature 并入 `im` |
| `p2p_mailbox_handler_test.rs` | required-features | im | ADR-0001：上游 `p2p` feature 并入 `im` |
| `p2p_mailbox_memory_test.rs` | required-features | mp-im/server | 随独立 IM 邮箱模块迁入 `crates/mp-im/tests` |
| `p2p_mailbox_postgres_test.rs` | required-features | im | ADR-0001：上游 `p2p` feature 并入 `im` |
| `p2p_mailbox_quota_cleanup_test.rs` | required-features | mp-im/server | 随独立 IM 邮箱模块迁入 `crates/mp-im/tests` |
| `p2p_mailbox_schema_contract_test.rs` | required-features | im | ADR-0001：上游 `p2p` feature 并入 `im` |
| `p2p_peer_handler_test.rs` | required-features | im | ADR-0001：上游 `p2p` feature 并入 `im` |
| `p2p_peer_memory_test.rs` | required-features | mp-im/server | 随独立 IM 对等端模块迁入 `crates/mp-im/tests` |
| `pg_test_db_harness_contract_test.rs` | keep |  |  |
| `production_repository_backend_contract_test.rs` | keep |  |  |
| `protocol_id_allocator_scylla_contract_test.rs` | gate-scylla | scylla, im |  |
| `protocol_message_migration_contract_test.rs` | gate-im | im |  |
| `protocol_server_scylla_repair_dispatcher_test.rs` | gate-scylla | scylla, im |  |
| `push_bridge_delivery_test.rs` | gate-im | im |  |
| `push_observability_runtime_test.rs` | gate-im | im |  |
| `redis_observability_runtime_test.rs` | keep |  |  |
| `refresh_session_repo_contract_test.rs` | keep |  | P0 必绿 |
| `report_repository_postgres_contract_test.rs` | delete |  | 社交 / bot |
| `rpc_stub_inventory_contract_test.rs` | gate-im | im |  |
| `sdk_backend_integration_test.rs` | delete |  | 依赖 `uakweb-sdk-core` dev-dep；SDK 对接测试改到 `sdk/tests` |
| `search_filter_safety_contract_test.rs` | required-features | search-typesense | 上游已有 |
| `search_integration_test.rs` | required-features | search-typesense | 上游已有 |
| `search_models_test.rs` | required-features | search-typesense | 上游已有 |
| `search_vector_hybrid_test.rs` | required-features | search-typesense | 上游已有 |
| `sensitive_logging_contract_test.rs` | keep |  |  |
| `storage_integration_test.rs` | keep |  |  |
| `storage_parity_contract_test.rs` | keep |  |  |
| `support/device_token_endpoint_key_version_contract.rs` | gate-im | im | 仅被 gate im 测试 include |
| `support/device_token_endpoint_outbox_cluster_contract.rs` | gate-im | im | 仅被 gate im 测试 include |
| `support/device_token_endpoint_sql_contract.rs` | gate-im | im | 仅被 gate im 测试 include |
| `support/pg_test_db.rs` | keep |  | modify：`ab_` schema / 前缀改名 |
| `support/send_fixture.rs` | gate-im | im | 仅被 gate im 测试 include |
| `support/storage_parity_contract.rs` | keep |  | modify：`ab_` schema / 前缀改名 |
| `support/storage_parity_contract_auth.rs` | keep |  | modify：`ab_` schema / 前缀改名 |
| `support/storage_parity_contract_im.rs` | gate-im | im | 仅被 gate im 测试 include |
| `support/updates_store_parity_contract.rs` | gate-im | im | 仅被 gate im 测试 include |
| `tenant_app_mapping_repository_postgres_contract_test.rs` | gate-im | im | 任务 6.15：`tenant_app_id_mappings` 在 `ab_im`（ADR-0007） |
| `tenant_app_mapping_scylla_test.rs` | gate-scylla | scylla |  |
| `tenant_repository_postgres_contract_test.rs` | keep |  | P0 必绿 |
| `updates_async_difference_test.rs` | gate-im | im |  |
| `updates_postgres_migration_contract_test.rs` | gate-im | im |  |
| `updates_postgres_runtime_test.rs` | gate-im | im |  |
| `updates_redis_seq_queue_lifecycle_test.rs` | gate-im | im |  |
| `updates_scylla_runtime_test.rs` | gate-scylla | scylla, im |  |
| `updates_shared_mq_two_node_test.rs` | gate-im | im |  |
| `updates_store_parity_contract_test.rs` | gate-im | im |  |
| `user_repository_postgres_contract_test.rs` | keep |  | P0 必绿 |
| `user_repository_postgres_observability_test.rs` | keep |  | P0 必绿 |
| `user_repository_scylla_observability_test.rs` | gate-scylla | scylla |  |
