# 测试策略

> 版本 v0.1 · 2026-10-29。纪律来自 AI-TDD.md（先失败测试、编译失败不算 RED、禁止放宽测试求绿、`todo!()` 桩）；接口来自 `api/catalog.md`；状态机来自 `db/state-machines.md`；限制值来自 `nfr/slo-capacity-limits.md`。
> [搬: `AI-TDD.md`、`crates/backend/tests/*`（契约测试模式）、`crates/backend/scripts/run-cargo-test-strict.sh`、`scripts/migrate/test-env.sh`] [参: `docs/agent-base/detailed-design/testing/strategy.md`]。

## 1. 分层

| 层 | 范围 | 外部依赖 | 速度 | 位置 | CI |
|---|---|---|---|---|---|
| L0 单元 | 状态机、`version_code` 铸造、灰度分桶、包校验、签名、配额计算、语言协商、scrubber、错误映射 | 全部替身（只在 trait 边界） | < 10ms/例 | `src/**` `#[cfg(test)]`；vitest | 阻断 |
| L1 契约 | 仓储 `*_postgres_contract_test.rs`、序列化 golden、catalog 契约、事件 outbox 信封、SDK 跨语言 fixture | 真实 PG17（容器）/ 录制样本 | < 100ms–1s/例 | `crates/mp-server/tests/` | 阻断 |
| L2 集成 | 多模块协作：上传 → 审核 → 发布 → 清单 → 搜索 → 事件；OAuth 全流程；RLS 故障注入 | PG17 + Redis + MinIO + Typesense（容器） | < 5s/例 | `tests/it_*.rs` | 阻断 |
| L3 E2E | 三控制台 Playwright；宿主 demo App 走启动检查并拉真实清单 | staging 或 compose 全栈 | < 30s/例 | `web/e2e`（`frontend/consoles.md` §1）、`examples/host-demo` | 合并后 |

规则：
- 命名 `should_<expected>_when_<condition>`（Rust）；vitest `it('should … when …')`。
- Given-When-Then 分段；一个测试一个行为（表驱动用 `rstest` `#[case]`）。
- 禁止 `#[ignore]` 跳过失败测试；慢测试用 `#[ignore = "slow: …"]` 且单独 `--ignored` job。`run-cargo-test-strict.sh` 发现 "Skipping" 输出以退出码 86 失败 [搬]。
- 每个 L1/L2 测试独立数据库或独立租户，`test-env.sh run -- <cmd>` 随机端口容器、结束销毁 [搬]。

## 2. 覆盖与质量门禁

| 指标 | 门槛 |
|---|---|
| 改动行覆盖（`cargo llvm-cov --diff`） | ≥ 90% |
| 错误路径（返回 `Err` / 错误码分支） | 100% 有测试 |
| 新增错误码 | 每个码至少一个触发测试 + 三语言 i18n key 测试 |
| 日志脱敏 | 审计 / INFO 输出含敏感字段的路径有断言（只断言 D 类不出现，不断言 DEBUG 文案） |
| 变异测试 | `cargo mutants` 对 `mp-release::bucket`、`mp-miniapp::validate`、`mp-auth::token` 每周跑，存活率 ≤ 10% |
| 前端 | vitest 行覆盖 ≥ 70%（composables 与 store）；组件快照禁止盲更新 |

## 3. 契约测试目录（L1，每行一个文件）

所有仓储测试共有用例：`should_return_zero_rows_when_tenant_unset`（RLS 失败关闭）、`should_reject_write_when_tenant_unset`、`should_not_see_other_tenant_rows_when_tenant_b_set`，以及 diesel `Instrumentation` 断言每条 SQL 含 `tenant_id` 谓词或显式 `system` 标记（`assert_tenant_predicate!` 宏）。

| 编号 | 文件 | 关键用例（除共有用例外） |
|---|---|---|
| CT-01 | `tenant_repository_postgres_contract_test.rs` [搬] | 状态迁移 pending→active→suspended；`revision` 冲突 3901 |
| CT-02 | `user_repository_postgres_contract_test.rs` [搬] | `public_id` 唯一；`account_kind` CHECK |
| CT-03 | `menu_repository_postgres_contract_test.rs` [搬] | 菜单与 Casbin 同步 |
| CT-04 | `casbin_integration_test.rs` [搬] | 三 aud 种子策略；跨域拒绝；`*` 域平台角色 |
| CT-05 | `idempotency_repository_postgres_contract_test.rs` | 同 key 同 hash 回放；不同 hash 3900；过期清理 |
| CT-06 | `plan_quota_repository_postgres_contract_test.rs` | 原子扣减并发 50 次不超限；月度 period 切换 |
| CT-07 | `host_app_repository_postgres_contract_test.rs` | key rotating 期双 key 可验；revoked 拒绝 |
| CT-08 | `developer_org_repository_postgres_contract_test.rs` | 单 owner 唯一索引；成员子表 EXISTS 策略 |
| CT-09 | `miniapp_repository_postgres_contract_test.rs` | 同租户同名 3002；`app_alias` 正则与唯一 |
| CT-10 | `miniapp_version_repository_postgres_contract_test.rs` | 同小程序只允许一个在审；状态守卫 3103 |
| CT-11 | `review_repository_postgres_contract_test.rs` | `trg_review_no_self` 拒绝；claim 超时 2h 释放；`(version_id, stage)` 唯一 |
| CT-12 | `release_repository_postgres_contract_test.rs` | `ux_release_slot` 活动槽唯一；`version_code` 单调；回滚铸新号；`FOR UPDATE` 串行 |
| CT-13 | `host_binding_repository_postgres_contract_test.rs` | `(miniapp_id, host_app_id)` 唯一 |
| CT-14 | `oauth_client_repository_postgres_contract_test.rs` | sandbox/production 各一；`client_id` 规则 |
| CT-15 | `authorization_code_repository_postgres_contract_test.rs` | `ck_code_ttl` > 60s 拒绝；S256 CHECK；一次消费 |
| CT-16 | `refresh_family_repository_postgres_contract_test.rs` | generation 轮换；重用整族吊销；access 级联吊销 |
| CT-17 | `consent_repository_postgres_contract_test.rs` | 撤销级联 token；`(user, miniapp)` 唯一 |
| CT-18 | `device_key_repository_postgres_contract_test.rs` | `(host_app_id, device_hash)` 唯一；吊销级联族 |
| CT-19 | `signing_key_repository_postgres_contract_test.rs` | next→current→retired；JWKS 同时含 next+current |
| CT-20 | `audit_repository_postgres_contract_test.rs`、`audit_archive_postgres_contract_test.rs` | 只追加权限、当月及未来三个月分区、MinIO Parquet 全量读回、断线保留及恢复、迟到追加保护 |
| CT-21 | `approval_repository_postgres_contract_test.rs` | `ck_two_person`；24h 过期；执行幂等 |
| CT-22 | `webhook_delivery_repository_postgres_contract_test.rs` | `event_id` 唯一；退避计划；50 次 disabled |
| CT-23 | `search_outbox_postgres_contract_test.rs` | generation 递增；旧 generation 丢弃；delete 覆盖 upsert |
| CT-24 | `analytics_outbox_postgres_contract_test.rs` | `dedup_key` 唯一；flush 水位 |
| CT-25 | `file_repository_postgres_contract_test.rs`、`upload_session_service_postgres_contract_test.rs`、`upload_session_reaper_postgres_contract_test.rs` | `scope` CHECK；5 个 4 MB 文件竞争剩余 10 MB，2 个成功，3 个返回 3700 并清理对象；回滚发布；同事务释放配额；上传会话过期 |
| CT-26 | `storage_parity_contract_test.rs` [搬] | PG 与 Scylla 同 trait 结果一致（feature `scylla-backend`） |
| CT-27 | `sensitive_logging_contract_test.rs` [搬] | D 类字段 `[REDACTED]`；`Secret<T>` 不泄露 |
| CT-28 | `migration_lock_contract_test.rs` | lock 与嵌入文件一致；`check` 发现未 RLS 的新表 |
| CT-29 | `catalog_contract_test.rs`（生成） | 每方法：错误码集合封闭；幂等语义；权限负例（无角色 → 1103）；aud 交叉 → 1102 |
| CT-30 | `alert_rules_contract_test.rs` | 规则覆盖 `ops/observability.md` §6 全部 ID |
| CT-31 | `manifest_token_repository_postgres_contract_test.rs` | 只存 hash；轮换后新旧并存 7 天；吊销 / 过期拒绝；宿主 suspend 级联吊销 |
| CT-32 | `launch_ticket_repository_postgres_contract_test.rs` | 只存 hash；`expires_at` 清理；跨租户 0 行 |
| CT-33 | `device_session_repository_postgres_contract_test.rs` | `mpdv_` 只存 hash；按日分区写入；`device_key` 吊销后会话失效 |
| CT-34 | `upload_session_repository_postgres_contract_test.rs` | `purpose=package` 会话 open→completed / aborted / expired；缺片 complete → 1603 |
| CT-35 | `inbox_repository_postgres_contract_test.rs` | 按 `(recipient, surface)` 隔离；`mark_read{all}` 只影响本人 |
| CT-36 | `permissions_catalog_contract_test.rs` | `permissions.json` 解析成功；`methods` 键集合 = catalog 方法 ID 集合；角色与 catalog 角色列一致（`product/user-stories.md` 附录 A 规则 1） |

## 4. 状态机属性测试（L0，proptest）

| 编号 | 对象 | 属性 |
|---|---|---|
| SM-01 | 版本状态 | 随机动作序列下：只经 `db/state-machines.md` §1 的合法边；终态 `rejected` 无出边；同小程序任意时刻 `*_review` ≤ 1 |
| SM-02 | 审核单 | `decided_by ≠ submitted_by` 恒成立；终态不可改 |
| SM-03 | 发布槽 | 任意 create/rollout/rollback 序列后：每小程序活动 `stable` ≤ 1、`candidate` ≤ 1；`version_code` 严格递增；ratio 单调不减直至 full |
| SM-04 | 上下架 | 租户不能解除 `platform_offline`；`listing` 与版本 `offline` 一致 |
| SM-05 | refresh 族 | 任意刷新 / 重放序列：重用旧 generation 后族内无有效 token |
| SM-06 | 审批 | `approved_by ≠ requested_by`；`executed` 至多一次 |

## 5. OAuth 一致性测试（L2）

| 编号 | 用例 | 期望 |
|---|---|---|
| OA-01 | `should_issue_tokens_when_pkce_verifier_matches` | 200，`mpat_`/`mprt_`/`id_token` |
| OA-02 | `should_reject_when_code_verifier_wrong` | 3411 `invalid_grant` |
| OA-03 | `should_reject_plain_challenge_method` | 400 `invalid_request` |
| OA-04 | `should_revoke_family_when_code_reused` | 第二次 3411，第一次产生的 token 失效 |
| OA-05 | `should_reject_when_code_older_than_60s` | 3411 |
| OA-06 | `should_revoke_family_and_emit_webhook_when_refresh_reused` | 3415；`authorization.revoked(reason=refresh_reuse)` |
| OA-07 | `should_return_consent_required_when_scope_not_granted` | `status:'consent_required'` |
| OA-08 | `should_reject_scope_not_approved_for_app` | 3412 |
| OA-09 | `should_reject_scope_disabled_by_tenant` | 3412 |
| OA-10 | `should_reject_client_secret_wrong` / `ip_not_allowed` | 3410 |
| OA-11 | `should_reject_redirect_uri_mismatch` | 3417 |
| OA-12 | `should_invalidate_tokens_within_5s_when_consent_revoked` | introspect `active=false` |
| OA-13 | `should_validate_id_token_with_jwks_next_and_current_during_rotation` | 两 kid 均可验 |
| OA-14 | `should_reject_device_session_from_other_host_app` | 1102 |
| OA-15 | `should_map_code2session_to_openid_scope` | 与授权码换取得到同 `openid` |
| OA-16 | `should_reject_mp_request_to_non_whitelisted_domain`（SDK） | 3416 |
| OA-17 | OIDC discovery | `code_challenge_methods_supported == ["S256"]` |
| OA-18 | `should_issue_device_session_when_challenge_signed` | `oauth.device.challenge` → Ed25519 签名 → `oauth.device.session` 返回 `mpdv_`（24h）；挑战重放 3411 |
| OA-19 | `should_reject_device_binding_when_device_limit_reached` | 1206 |
| OA-20 | `should_issue_sdk_token_via_token_device` | `client_id=<app_id>.sdk` + `Authorization: Device` 换得 `aud=<app_id>.sdk` 的 `mpat_`，无 id_token；与机密客户端 token 族独立 |
| OA-21 | `should_return_insufficient_scope_when_open_api_scope_missing` | 3419（非 3412） |
| OA-22 | `should_revoke_both_families_when_consent_revoked` | `<app_id>` 与 `<app_id>.sdk` 两族同时失效 |

## 6. 清单、清单令牌与启动检查（L0 + L2）

| 编号 | 用例 | 期望 |
|---|---|---|
| MF-01 | `should_return_same_slot_when_same_device_and_app` | 1,000 次稳定 |
| MF-02 | `should_distribute_within_1pp_when_ratio_r` | 10 万合成 `device_hash`，`ratio ∈ {1,5,20,50,99}`，偏差 ≤ 1 个百分点 |
| MF-03 | `should_keep_device_in_candidate_when_ratio_increases` | r1 < r2 时 r1 命中集 ⊆ r2 |
| MF-04 | `should_bucket_independently_across_apps` | 同设备不同 app 相关性 < 0.05 |
| MF-05 | [`manifest-bucketing-vectors.json`](../../contracts/fixtures/manifest-bucketing-vectors.json) | 同一组 20 个输入在 Rust、Kotlin、Swift 和 TypeScript 中计算结果一致，预期值由 [C 版 XXH64](https://github.com/Cyan4973/xxHash/blob/v0.8.3/xxhash.h) 生成 |
| MF-06 | `should_return_not_in_rollout_when_no_stable_and_not_bucketed` | 3302 |
| MF-07 | `should_return_delisted_when_platform_offline` | 3301（非 2xx + 信封） |
| MF-08 | `should_accept_manifest_with_mt_only_and_ignore_ts_sign` | 只带 `mt`、`lang` 成功；附错误 `ts/sign` 仍成功（R26） |
| MF-09 | `should_reject_manifest_when_mt_revoked_or_expired` | 3404；轮换并存期新旧均成功 |
| MF-10 | `should_filter_by_min_dimina` | 3302 `dimina_too_old` |
| MF-11 | `should_set_no_store_header` | `Cache-Control: no-store` |
| MF-12 | `should_return_web_base_url_for_web_host` | Web 宿主 `data.webBaseUrl` 存在，原生宿主不存在（R30） |
| MF-13 | `should_issue_launch_ticket_when_allowed` | `dist.launch.check` → `allowed=true` + `mplt_` |
| MF-14 | `should_refuse_launch_when_delisted_or_offline` | `delisted` → `allowed=false, action=keep`；`tenant_offline` / `platform_offline` → `action=uninstall`；租户 / 小程序 suspended → `reason=suspended` |
| MF-15 | `should_reject_launch_check_when_ts_skew_over_300s` | 3401（头签名） |
| MF-16 | `should_rotate_manifest_token_within_7_days_of_expiry` | `dist.manifest_token.rotate` 返回新令牌，旧令牌 7 天内仍有效 |
| MF-17 | `should_expire_cdn_package_url_after_10min` | `packageUrl` 签名 10 分钟后对象存储拒绝 |
| MF-18 | `should_sample_platform_review_within_2pp` | `tenant_then_platform`、抽审 20%，1 万样本偏差 ≤ 2pp（`services/mp-review.md` §12） |
| MF-19 | `should_delete_user_and_revoke_all` | 终端用户删除：PII 清空、consent / token / device 吊销、`user.deleted` webhook；PII reveal 写审计（schema §14） |

## 7. 包校验 fixture（`tests/fixtures/packages/`）

| 编号 | fixture | 期望 |
|---|---|---|
| PK-01 | `valid_minimal.zip`（`main/app-config.json` + `main/logic.js`） | `dev`，scan pass |
| PK-02 | `valid_with_subpackages.zip` | pages / subpackages 解析正确 |
| PK-03 | `zip_slip_dotdot.zip`（`../../etc/x`） | `invalid`，`zip-slip` |
| PK-04 | `zip_slip_absolute.zip`、`symlink.zip` | 同上 |
| PK-05 | `missing_logic_js.zip` | 3100，`details.missing=["main/logic.js"]` |
| PK-06 | `missing_app_config.zip` | 3100 |
| PK-07 | `oversized_main.zip`（主包 > 4 MB，基础套餐） | 3101 |
| PK-08 | `too_many_files.zip`（5001） | 3100 |
| PK-09 | `zip_bomb.zip`（压缩比 > 100） | 3100，不 OOM |
| PK-10 | `appid_mismatch.zip` | 3102 |
| PK-11 | `appid_alias_ok.zip` | pass |
| PK-12 | `forbidden_eval.zip`、`forbidden_new_function.zip` | 3105 |
| PK-13 | `remote_script.zip` | 3105 |
| PK-14 | `secret_literal.zip` | scan warn |
| PK-15 | `undeclared_domain.zip` | scan warn |
| PK-16 | `corrupt.zip`（截断） | 3100 |

fixture 由 `scripts/fixtures/gen-packages.mjs` 生成并提交；`cargo fuzz` 目标 `validate_package` 每季度 24h。

## 8. 搜索 / 分析

| 编号 | 测试 | 内容 |
|---|---|---|
| SA-01 | `search_outbox_flow_test` | 发布 → outbox upsert → 引擎可见 ≤ 60s；下架 → delete；查询时二次校验 `listing`（下架后旧文档不返回） |
| SA-02 | `search_engine_contract_test::should_scope_native_search_to_the_selected_tenant_and_category`、`search_filter_safety_contract_test` | 两种原生引擎查询混合租户的夹具时只返回指定租户和类别；无效值及冲突的混合查询租户返回 1001 |
| SA-03 | `search_fallback_test` | PG17 真实应用角色验证租户、组织与宿主条件，覆盖引擎关闭和断线、翻译、字面通配符、相关度及 20 项上限。分发侧分别返回 3500 和 3501 |
| SA-04 | `search_rebuild_request_test`、`search_document_postgres_contract_test`、`search_queue_postgres_contract_test`、`search_indexer_contract_test` | PG17 验证并发请求、源键分页、最近代和提交水位。原生引擎验证持续写入、二次追平、失败回滚、中断恢复和 24 小时保留 |
| SA-05 | `analytics_backend_parity_contract_test` | 同一事件集写入 DuckDB 与 ClickHouse（容器），六个 metric（dau, mau, launches, update_funnel, version_distribution, retention）结果逐行相等；`dedup_key` 去重一致 |
| SA-06 | `analytics_fallback_test` | 后端停止 → 读 `daily_snapshot`，`details.partial=true` |
| SA-07 | `device_registration_route_postgres_contract_test::events_batch_test` | 受限 PG17 及真实 API 进程验证 500 条成功，501 条和超过 1 MiB 返回 1001，无效签名拒绝，跨租户事件丢弃。原生 SDK 签名回执、重传去重、事务回滚及每 Host Key 120 RPM |

Rust workflow 的 `analytics-parity` 使用 ClickHouse `analytics` compose profile 和一次性 PG17，执行 SA-05、CT-24、后端 schema、flusher 隐私哨兵和就绪探针契约。`test-features (all)` 对全部 `mp-server` 目标进行编译检查，并把全 feature 的 Clippy 告警作为错误处理。

`g4-adapters` 汇总 Redis 三种拓扑、Basu 与 NATS、双搜索引擎、双分析后端，以及 PG17 和 MinIO 上的存储、审计与上传会话契约。作业摘要和 `g4-adapters-<run_attempt>` 构建产物保存提交 SHA 与五个作业的结果。任一作业失败、取消或跳过时，汇总作业返回失败。SA-01 的发布与下架全链路待接通发布服务后加入搜索作业，验收状态见 F4 14.1。 [CI 工作流](../../../.github/workflows/rust.yml) [F4 任务](../../../openspec/changes/f4-platform-adapters/tasks.md)

## 9. SDK 测试目录（ID 定义在各 SDK 文档，本表只登记归属）

| 范围 | ID | 定义处 |
|---|---|---|
| 桥协议（四端同 fixture） | BR-01 – BR-11 | `sdk/ext-bridge-protocol.md` §12 |
| 小程序 JS 壳 | JS-01 – JS-08 | `sdk/miniapp-js-api.md` §15 |
| SDK 内核 | SC-01 – SC-12 | `sdk/mp-sdk-core.md` §13 |
| 绑定 / 平台壳 | BD-01 – BD-04 | `sdk/bindings.md` §11 |
| 控制台 SDK | CS-01 – CS-14 | `sdk/console-sdk.md` §10 |

控制台 SDK 面矩阵：能力面 {http-only（dev / tenant 包）, combined（ops 包，P7 起）} × 引擎 {wasm（headless Chrome）, TS 回退（Node）}；realtime-only（CS-02）在 P7 启用。每单元覆盖 CS-01、CS-04、CS-05、CS-06、CS-07、CS-08、CS-09、CS-13。

### 原生 Wire2 文件队列

在隔离环境迁移 `core,im`，以具备运行时角色的账号启动 `mp-server` 的 API 和 IM 监听。配好文件存储及测试账号，并向客户端提供网关的 X25519 公钥与独立的测试设备私钥。各指定为 64 个十六进制字符。在 `MP_WIRE2_ENVELOPE_V2_HOSTS` 配置该账号的租户、协议 app 1 和握手引用，引用默认 `app_default`，可通过 `AB_WIRE2_APP_REF` 指定。 [本地 IM 网关](../ops/deployment.md#22-本地-im-网关就绪检查)

```sh
SDK_BACKEND_BASE_URL="$file_backend_url" \
E2E_TEST_USERNAME="$file_test_username" E2E_TEST_PASSWORD="$file_test_password" \
AB_WIRE2_SERVER_PUBKEY="$wire2_server_public" AB_WIRE2_DEVICE_KEY="$fixture_device_private" \
  cargo test --locked -p mp-sdk-core --features im \
  --test file_manager_backend_queue_integration_test -- --ignored --nocapture
```

用例用 `X-Wire2-Device-Key` 登录，并让普通接收连接和两个独立文件连接在 Wire2 握手时证明同一设备。文件连接提议 `im.envelope.v2`，再用首条 `WITHOUT_UPDATES` 文件 RPC 选定角色。并发 RPC 检查实际下载字节、普通连接无更新以及文件连接无额外帧。HTTP 队列用同账号登录，检查上传与下载暂停、恢复、取消，以及资源任务对分片临时文件的清理。

### 浏览器认证文件队列

为测试账号配置可用的 `/api/v1/auth/login`。测试使用 `mp-server` 的本地文件存储、已迁移的 PostgreSQL 和编译后的 Web/WASM 包。文件服务在该隔离环境中设置 `APP__FILESYSTEM__UPLOAD__MULTIPART_THRESHOLD=1` 与 `APP__FILESYSTEM__UPLOAD__PART_SIZE=2`，让 6 字节文件走三个分片。

```sh
MP_TEST_WASM_IM_PKG="$wasm_package" \
MP_TEST_FILE_BACKEND_BASE_URL="$file_backend_url" \
E2E_TEST_USERNAME="$file_test_username" E2E_TEST_PASSWORD="$file_test_password" \
  node sdk/platforms/web/browser/upload-queue-backend.mjs
```

Chrome 使用真实账号登录。测试代理转发到文件服务，在第二片上传完成后暂留响应。新页面挂接同一 IndexedDB，走原会话并补传未确认分片。用例检查文件与会话身份、真实服务的分片返回码，以及鉴权下载的逐字节内容。

验证浏览器直传时，另设 `MP_TEST_FILE_BACKEND_S3_ORIGIN` 为隔离对象存储的浏览器可达 origin。文件服务采用 `direct_s3`，将 `APP__FILESYSTEM__UPLOAD__PART_SIZE` 设为 `5242880`，沿用 1 字节分片阈值。对象存储允许测试页面的跨源 PUT 并暴露 `ETag`。用例把第一批 URL 有效期缩短至 4 秒，核对原第二片 URL 确实返回 403，浏览器只刷新第 2、3 片。最后从真实文件服务下载 10,485,762 字节并核对 SHA-256。

## 10. E2E 旅程

| ID | 控制台 / 端 | 旅程 | 对应前端旅程（`frontend/consoles.md` §13.3） |
|---|---|---|---|
| E-DEV-01 | 开发者 | 注册 → 邮件验证 → 建组织（pending）→ 租户批准后登录 → 建小程序 → 拿到 secret 一次 | J01 前半 |
| E-DEV-02 | 开发者 | 上传包（≤ 20 MB 单请求与 > 20 MB 分片各一次）→ validating → dev → 提审 → 驳回原因可见 | J01 后半、J02 |
| E-DEV-03 | 开发者 | 已批准 → 灰度 10% → 扩到 100% → 回滚 → 事件列表 | J03 |
| E-DEV-04 | 开发者 | OAuth 客户端配置、域名白名单、Webhook 测试 ping | J04 |
| E-TEN-01 | 租户 | 自定义品牌加载 → TOTP 登录 → 建宿主 App → 签发 Host Key（明文一次）→ 批准绑定 | J05、J06 |
| E-TEN-02 | 租户 | 审核队列 claim → checklist → 通过；审本人提交按钮禁用 | J02 |
| E-TEN-03 | 租户 | 强制下架 → 清单 3301 且 `launch.check` `action=uninstall` → 恢复 | — |
| E-TEN-04 | 租户 | 审计导出；站内信未读 → 全部已读 | — |
| E-OPS-01 | 运营 | 租户申请批准 → 建租户 → 邀请 Owner → 设套餐 | J07 前半 |
| E-OPS-02 | 运营 | 平台复核抽审；强制下架发起 → 第二人批准 → 执行；封禁租户第二审批 | J07 后半 |
| E-OPS-03 | 运营 | 搜索索引重建、分析后端健康 | — |
| E-WEB-01 | 账户 H5 | 我的授权列表与撤销 | J08 |
| E-SEC-01 | 全部 | `VITE_MP_UI_GATES=N` 构建下服务端仍 1103；token 过期单飞刷新与重放；1102 静默登出、1301 弹窗登出 | J09、J10 |
| E-HOST-01 | 宿主 demo（Android 模拟器、iOS 模拟器、Harmony 真机、Web） | `dist.device.register` → `launch.check` → 带 `__mpt` 启动 → dimina 用 `mt` 拉清单 → 下载 → sha256 → 运行 → 桥调用携带票据 → 事件上报入库 | — |
| E-HOST-02 | 宿主 demo | 下架后再次启动被拒；离线启动沿用缓存拒绝结果 | — |

## 11. 阶段验收（P0–P7）

> 研发计划已改为 F + MVP1–MVP5。下列 P0–P7 清单按 `01-review-and-readiness.md` §8 归入新阶段：F 的验收 = P0 全部 + 该表列入 F 的各项。

每项必须以列出的测试 ID 全绿为证据；ID 定义见本文 §3–§10、§13 与各 SDK / 前端文档。

**P0 基座搬迁**
- [ ] `cargo test` 全绿（搬迁的认证 / 租户 / Casbin / 菜单 / 文件 / i18n / 缓存 / 存储测试），strict 脚本无跳过：CT-01、CT-02、CT-03、CT-04、CT-25、CT-26、CT-27
- [ ] `mp-db.sh up` 一键完成迁移 + roles + rls；`mp-migrate check` 通过：CT-28
- [ ] 三控制台用 `@mp/console-sdk` 登录、动态菜单、按钮码、登出码：CS-04、CS-06、CS-11、CS-13；前端单元 `menu-to-elegant`、`mapSdkError`
- [ ] IM 代码在 `--no-default-features` 下不编译；SDK 分叉编译矩阵：SC-04、BD-01、`migration/sdk-fork-plan.md` §7 前两项
- [ ] P0 告警最小集与 scrubber 泄漏测试：CT-30、CT-27

**P1 SaaS、开发者域、契约生成**
- [ ] `catalog-drift` job 绿；`product-check` 覆盖 100% 方法 ID：CT-29、CT-36、CS-10、CS-14
- [ ] 套餐 / 配额原子扣减；租户申请 → 建租户：CT-06、CT-01、E-OPS-01
- [ ] 组织 / 成员 / 邀请；单 owner 约束：CT-08、E-DEV-01
- [ ] 包上传（单请求 + 分片）与全部 fixture：PK-01 – PK-16、CT-34、CT-05
- [ ] 新仓储契约测试含 RLS 未设租户拒绝：CT-05 – CT-36 共有用例

**P2 审核与发布**
- [ ] 状态机属性测试：SM-01 – SM-06；`trg_review_no_self`：CT-11
- [ ] 三种审核模式 + 抽审比例偏差 ≤ 2pp：CT-10、CT-11、SM-02、MF-18
- [ ] release 双槽、`version_code` 单调、回滚铸新号：CT-12、SM-03
- [ ] 三级上下架；平台强制下架走审批：SM-04、CT-21、E-TEN-03、E-OPS-02
- [ ] E2E：E-DEV-02、E-DEV-03、E-TEN-02、E-TEN-03、E-OPS-02

**P3 分发与宿主接入**
- [ ] 分桶确定性与 golden vector：MF-01 – MF-05
- [ ] 清单令牌、启动检查、Web `webBaseUrl`：MF-06 – MF-16、CT-31、CT-32
- [ ] 签名窗口 / key rotating / revoked：CT-07、MF-15
- [ ] 桥协议四端：BR-01 – BR-11、JS-01 – JS-08、BD-02、BD-03；E-HOST-01、E-HOST-02
- [ ] CDN 签名 URL 过期 10 分钟：MF-17
- [ ] 清单压测：PF-01、PF-02、PF-03

**P4 搜索、分析、SDK 内核**
- [ ] 搜索 / 分析：SA-01 – SA-07、CT-23、CT-24
- [ ] mp-sdk-core 三端 `cargo check` 与内核用例：SC-01 – SC-07、SC-10 – SC-12；控制台 SDK 矩阵（§9）
- [ ] 降级：SA-03、SA-06；事件摄入 PF-05

**P5 授权中心**
- [ ] OAuth 一致性：OA-01 – OA-22；仓储 CT-14 – CT-19、CT-33
- [ ] SDK 授权：SC-08、SC-09、JS-06；E-WEB-01
- [ ] JWKS 轮换演练：OA-13、CT-19
- [ ] Webhook 签名 / 重试 / 禁用：CT-22、E-DEV-04
- [ ] token 压测：PF-04
- [ ] 用户删除 / 导出流程与 PII reveal 审计：MF-19、AC-AUD-02
- [ ] 安全评审回执（`/oauth2`、`/v1/open` 渗透）：评审报告编号登记到 `security/threat-model.md`，阻断项为 0

**P6 加固**
- [ ] 双人审批全部高危动作：CT-21、SM-06、E-OPS-02；TOTP 强制：E-SEC-01
- [ ] 租户级限流：CS-12；混合负载与浸泡：PF-06、PF-07、PF-08
- [ ] Harmony NAPI 绑定 CI 阻断：BD-04、SC-05
- [ ] 前端 a11y 与视觉：`frontend/consoles.md` §12 axe 全路由零 serious

**P7 IM 与可选能力**
- [ ] feature `im` 迁移条件执行；`ab_im` 租户隔离契约 [搬: `im_tenant_scope_postgres_contract_test.rs`]
- [ ] 开放 API `open.im.messages.send` / `open.notify.send` scope 与配额：AC-IM-01 – AC-IM-05（L2 用例同名）
- [ ] 控制台 realtime：CS-02、CS-03（`admin.realtime.credentials.issue` 已入 catalog §5）
- [ ] P2P peer 证书吊销；E2EE 会话禁索引；安全评审（E2EE 密码学依赖审计）

## 12. 测试数据与种子

| 规则 | 内容 |
|---|---|
| 种子 | `scripts/seed/seed.rs`（`cargo run -p mp-seed -- --profile demo|load`）：system tenant、3 个租户（basic/standard/enterprise 套餐）、每租户 2 宿主、5 组织、各角色账号（口令 `local_dev_only`）、50 个小程序、fixture 包 |
| 负载种子 | `--profile load`：200 租户、20,000 小程序、10 万合成设备 id |
| 合成数据 | PII 使用保留号段（`+86 199 0000 xxxx`）、`@example.test` 邮箱；哨兵串 `MP_SENTINEL_` 供泄漏扫描 |
| 生产数据 | 禁止进入任何非生产环境 |
| fixture 版本 | 与 `contract_release_id` 绑定；catalog 变更触发重新生成并审阅 |
| 时间 | 注入 `Clock` trait；禁止测试中 `sleep` 等待 TTL（用可推进时钟） |

## 13. 性能测试计划

| 编号 | 场景 | 负载 默认值 | 通过阈值 |
|---|---|---|---|
| PF-01 | 清单 | 1,000 rps 持续 30 分钟，90% 缓存命中，10 万设备，20,000 app | p95 ≤ 80ms、p99 ≤ 200ms、错误 < 0.05%、3 个 api 实例 CPU < 70% |
| PF-02 | 清单冷缓存 | 300 rps，命中 0% | p95 ≤ 150ms；PG CPU < 60% |
| PF-03 | 发布风暴 | 100 个 app 同时 rollout，同时清单 1k rps | 新版本可见 ≤ 60s；无 5xx |
| PF-04 | token | 400 rps（authorization_code 20% + refresh 80%） | p95 ≤ 150ms；重用误判 0 |
| PF-05 | 事件摄入 | 50 批/s × 500 条 | flush lag ≤ 15 分钟；去重 100% |
| PF-06 | 上传 | 20 并发 8 MB 包 | 校验 p95 ≤ 90s |
| PF-07 | 控制台 | 200 并发用户混合读写 | p95 读 300ms / 写 500ms |
| PF-09 | 启动检查 | 500 rps `dist.launch.check`（与 PF-01 叠加） | p95 ≤ 80ms；错误 < 0.05% |
| PF-08 | 浸泡 | 0.6× 峰值 24h | 无内存增长 > 10%；连接池无泄漏 |

工具：k6（HTTP 场景，脚本 `perf/k6/*.js` 版本化）；清单场景用预生成的 `mpmt_` 令牌池（10 万设备，R26，无逐次签名），`launch.check` / 事件上报的头签名由 k6 扩展计算；报告对照 `nfr/slo-capacity-limits.md` §1 自动给出达标结论，作为阶段证据。
