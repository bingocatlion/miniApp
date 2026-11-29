# Tasks

> 跨 change 依赖写作 `依赖：fX 任务 N.M`（2026-10-30 已全部编号）；`交付给：` 表示本任务产物由对方任务使用。

## 1. crate 拆分、feature 门控与 ADR（第 1–2 周，BE3）

- [ ] 1.1 新建 `crates/mp-im`，把 f2 复制并加了 `cfg(feature="im")` 的 `messaging/**`、`updates/**`、`cluster/**`、`p2p/**` 与 `tenant_tx.rs::run_for_app` 按 design D1 / D2 移入 `src/{protocol,routing,handlers,push,tenancy.rs,mapping.rs,p2p}`；验证 `cargo check -p mp-im --features server` 通过。依赖：f2 任务 2.1、2.3、2.4（backend 整体复制与 `im` 门控）
  - 2026-11-29 建立 `mp-im/server` 并迁入全部集群模块。独立内存配置通过 37 项，实际 Redis 配置通过 38 项。服务端六进程合同通过，覆盖宿主配置、显式物理前缀、命名空间隔离和内存后端。协议、Updates、P2P 与租户事务继续迁移。
  - 2026-11-29 应用租户解析和事务已迁入 `mp-im/postgres`。P2P 邮箱领域和内存仓储已迁入 `mp-im/server`。独立测试 43 项、服务端 PG17 租户和邮箱合同 23 项通过。网关、Updates、P2P 平台适配和统一启停继续跟踪。
  - 2026-11-29 对等端发现、通话状态机、内存仓储和证书授权接口已迁入 `mp-im`。独立测试 47 项、服务端 P2P 合同 38 项与实际 Wire2 在线信令通过。平台数据库、证书实现和 worker 仍由服务端适配。
  - 2026-11-29 三组 P2P RPC 共 16 个方法已迁至 `mp-im`。宿主接入原注册表与部署的默认应用 ID。独立测试 48 项、服务端合同 68 项及 Wire2 双用户在线信令通过。
  - 2026-11-29 Updates 类型、存储契约、MessagePack 编解码、状态和差量计算、计数缓存及 Basu 总线已迁至 `mp-im`。独立默认配置 204 项，Redis 与追踪配置 207 项，服务端 PG17、Redis 和 NATS 合同共 31 项通过。平台存储与消费装配待继续拆分。
  - 2026-11-29 Updates 内存仓储、Redis 计数器与 SEQ 队列，以及 PTS、QTS、SEQ 和频道写入模块已迁至 `mp-im`。独立测试 289 项，Redis 与追踪配置 304 项。服务端组合回归和 PG17、Redis、NATS 合同共 33 项通过。
  - 2026-11-29 PostgreSQL Updates 生产后端、旧适配器、配置、推送端点标识与失败记录已迁至 `mp-im`。独立 PostgreSQL 配置通过 304 项，加入实际 Redis 后通过 319 项。服务端 PG17 和 Wire2 五个目标共 55 项通过。ScyllaDB 实库、消费装配和网关继续跟踪。
- [ ] 1.2 `mp-server` 增加 feature `im = ["dep:mp-im", "mp-im/server"]`，`main.rs` 只保留一处 `#[cfg(feature="im")]` 装配（`mp_im::start / stop`），feature 关闭时 `/v1/open/im` 与 `/oauth2/im:credentials` 走 fallback 返回 3800；验证 L0 用例 `should_return_3800_when_im_feature_disabled` 通过
  - 2026-11-29 默认构建实测整段 `/v1/open/im` 路径、通知发送和凭据入口返回 3800。启用 IM 后凭据入口仍校验认证。两种构建各通过 6 项严格回归，默认二进制的路由清单排除回退方法。独立 crate 的启动与关闭装配仍待 1.1。 [回归记录](../../../docs/bugfix/BugFix-20261129-open-im-disabled-fallback.md)
  - 2026-11-29 `mp-server/im` 已选择可选的 `mp-im/server`。默认与仅开启 Redis 的服务依赖树均排除 `mp-im` 和协议 crate。统一启停装配继续跟踪。
- [x] 1.3 按已接受的 ADR-0001、ADR-0003 再生成 `docs/contracts/catalog.json`：`oauth.im.credentials` 的设备会话认证与响应 DTO（含 `device_certificate`）、服务端 P2P 归入 `im`、`ab_im_p2p` 迁移；验证：生成器漂移检查通过、生成的 DTO 含全部响应字段。依赖：f1 任务 3.5、4.1、4.9（生成器）
  - 2026-11-25 生成器无漂移。catalog 与 Rust DTO 的 9 个响应字段吻合，路由注明设备会话认证。Cargo metadata 验证 8 个 P2P 目标均要求 `im`。`ab_im_p2p` 迁移定义已收录在 schema 设计，迁移与仓储实现见 7.1。
- [ ] 1.4 按 design D10 删除或 `cfg(any())` 屏蔽 `channel_*`、`matchmaking_*`、`feed_handlers`、`bot_assistant_handlers`、`contacts_users_handlers`、`*stickers_handlers`、`saved_gifs_handlers`、`legacy_secret_chat_handlers`、`e2ee_handlers`，并删除 `docs/migration/im-legacy-keep.md` 所列 f2 暂留文件（billing、assistant、社交仓储）及该清单，重建 IM 验收证据后恢复或删除 `rpc_stub_inventory_contract_test` 中 `#[cfg(any())]` 屏蔽的用例；同时处理 f2 任务 6.15 以 `cfg(any())` 屏蔽的用例（`db_connection_test` 的两个 matchmaking 用例、`im_alignment_repository_postgres_contract_test` 的 c04）与 `schema_im.rs` 中 `matchmaking` / `matchmaking_templates` 的编译占位表；验证 `cargo check -p mp-server --features im` 无告警，`rg -i 'billing|matchmaking' crates/mp-server/src crates/mp-im/src` 输出为空
- [ ] 1.5 CI 增加 `im`、`im,scylla-backend`、`im,mq-nats` 编译与测试组合，以及 `cargo tree -p mp-server -i mp-im-protocol` 默认 feature 为空的断言；验证 CI 对应 job 绿。依赖：f1 任务 2.6（CI 编译矩阵）
  - 2026-11-25 已加入三种 feature 的编译与 RPC 合同矩阵和默认依赖树断言。三个组合在本机各通过 19 项。GitHub Rust workflow 处于手动禁用状态，等待远端验收。

## 2. 上游测试移植（第 2–6 周，BE3）

- [x] 2.1 移植 IM 5 个测试（`im_alignment_repository_postgres_contract_test`、`im_message_visibility_scylla_contract_test`、`im_send_atomic_postgres_test`、`im_send_media_channel_postgres_test`、`im_tenant_scope_postgres_contract_test`），`[[test]] required-features=["im"]`；验证 `cargo test -p mp-server --features im --test im_*` 全绿（scylla 用例在 `im,scylla-backend` job）
  - 2026-11-24 本地四个 PostgreSQL 目标通过 36 例。Scylla 组合仍待实库验证。
  - 2026-11-27 使用 PostgreSQL 17.12 和 ScyllaDB 5.4.9 运行这五个目标，46 例全部通过。
- [ ] 2.2 移植 updates 7 个测试（`updates_async_difference_test`、`updates_postgres_migration_contract_test`、`updates_postgres_runtime_test`、`updates_redis_seq_queue_lifecycle_test`、`updates_scylla_runtime_test`、`updates_shared_mq_two_node_test`、`updates_store_parity_contract_test`）；验证对应 job 全绿
  - 2026-11-24 本地 PostgreSQL、Redis 7、NATS JetStream 组合验证六个目标共 41 例。Scylla updates runtime 和 parity 的 Scylla 侧待验证。
  - 2026-11-27 四种服务组合下七个本地目标共 59 例通过，包括真实 Scylla runtime 与 PostgreSQL/Scylla 两侧的 parity。远端 `rust.yml` 仍为 `disabled_manually`，对应 CI job 尚待验收。
  - 2026-11-27 真实 `ProtocolServer` 工厂已验证在 Tokio 中启动 ScyllaDB，并在服务对象释放后继续读写。Scylla runtime、NATS 双节点和双库 parity 复核 34 例通过。
- [x] 2.3 移植推送 3 个测试（`push_bridge_delivery_test`、`push_observability_runtime_test`、`external_push_native_repository_contract_test`）；验证全绿
  - 2026-11-24 本地带 `im` feature 按严格脚本执行，三个目标分别通过 6、9、1 例，无失败或跳过。证据见 `docs/gates/G4-f2.md`。
- [x] 2.4 移植设备 token 7 个测试（`admin_device_token_repository_contract_test`、`device_token_endpoint_{outbox_postgres_nats,repository_factory,repository_postgres,repository_scylla,sql_schema}_contract_test`、`device_token_repository_factory_contract_test`）；验证全绿
  - 2026-11-24 本地六个非 Scylla 目标共通过 8 例，包含 JetStream 确认及第二节点重试。Scylla 目标待实库验证。
  - 2026-11-27 七个目标共 18 例通过。ScyllaDB 九例覆盖租约、进程重开、并发版本与密钥停用保护。
- [x] 2.5 移植 `messages_received_queue_handler_test`、`dialog_repository_postgres_contract_test`（含 `tests/common/dialog_repository_contract.rs`）；验证全绿，至此 24 个测试计数脚本输出 `24/24 passed`
  - 2026-11-24 两个目标通过 4 例。对话仓储慢查询断言采用数据库内延迟，覆盖真实 SQL。累计 24 个目标仍待其余组验证。
  - 2026-11-24 已接入 `im-runtime-contracts` 作业。计数脚本在本机实际输出 `21/21 passed`。仓库 Rust workflow 仍处于手动禁用状态，完整 `24/24 passed` 待 Scylla 验收。
  - 2026-11-27 完整实库矩阵以计数脚本输出 `24/24 passed`，共 159 例、零失败及跳过。 [验收记录](../../../docs/gates/G4-f2.md)
- [ ] 2.6 移植其余 `im` 门控测试（`authorization_policy_*`、`protocol_*`、`rpc_stub_inventory_contract_test`、`file_v5_protocol_rpc_test`、`moderation_report_outbox_postgres_nats_two_node_contract_test`），测试夹具改用 `test_support` 直接造 IM 用户（design Risks）；验证 `run-cargo-test-strict.sh --features im` 无 Skipping、退出码 0
  - 2026-11-24 带 `im,redis-cache,mq-nats` 在本机严格运行 10 个目标，58 例通过。两项 JetStream 测试声明 `mq-nats` 并显式执行。Scylla 目标、任务 1.4 的旧证据处理和全量 IM 严格回归仍待完成。
- [ ] 2.7 G2 闸口（第 6 周）：提交 `--features im` 编译矩阵与上述测试的 CI 运行链接，确认无 `#[ignore]` 绕过；验证 G2 检查表中 f5 项勾选

## 3. 平台身份接入（第 4–8 周，BE3）

- [x] 3.1 增加 `mp_im` 迁移（`user_map`、`miniapp_bot`、`session`，DDL 按 `services/mp-im.md` §2b），仅 `mp-migrate up --features im` 执行并纳入 `rls.sql`；验证 `mp-migrate check` 通过且三表 RLS 共有用例（未设租户 0 行）通过。依赖：f2 任务 6.7、6.10、6.11（im 迁移集、RLS 与 `mp-migrate check`）
- [x] 3.2 实现 `mp-server im enable-host <host_ref> --env <environment>`，写 `ab_im.tenant_app_id_mappings`（`ab_app_id = host_app.id`，序列分配正数 `app_id`）；验证重复执行幂等、`app_id` 不变。依赖：f3 任务 4.1（`host_app`）
- [x] 3.3 实现 IM 标识派生（design D5）：并发安全分配 `user_map`，通过租户与宿主范围按需读取平台用户资料，`im_device_id` 由 `device_key.id` 派生并登记 `ab_im.device_ids`；验证 `should_allocate_single_im_user_when_concurrent_first_requests`（10 并发）与 `should_derive_same_device_id_when_same_device_key` 通过
  - 2026-11-25 已按用户确认的 ADR-0001 改用租户 HMAC。PG17 通过固定向量、旧 ID 复用及并发登记。
  - 2026-11-27 用户确认按需读取平台资料。0125 通过十并发单映射、旧版 ID 冲突和跨租户拒绝验收。`users.getFullUser` 实读平台最新昵称，验证跨宿主拒绝和角色授权。共 26 项回归通过，详见 [映射与资料验收](../../../docs/bugfix/BugFix-20261127-im-platform-user-mapping.md)。
- [x] 3.4 实现 `oauth.im.credentials` 设备会话路径：校验 `mpdv_` 已绑定 `mp_user`，签发 `aud=mp-im`、TTL 900s 的 `protocol_token`，返回 spec 所列字段；验证 L2 `should_issue_im_credentials_when_device_session_bound` 通过。依赖：f3 任务 6.1（租户密钥）、7.6、7.7（设备会话）、8.1、8.2（终端用户映射）；任务 1.3、3.3
  - 2026-11-27 使用 PG17.12 和实际 Auth 进程验证签发、短期会话、稳定 ID、JWT 验签和证书条件返回。用户确认关闭 P2P 时省略设备证书。见 [签发验收](../../../docs/bugfix/BugFix-20261127-im-device-credential-issuance.md)。
- [x] 3.5 实现用户 token 路径（`mpat_` 且 scope 含 `im.session`，缺 scope 返回 3801）；验证 L2 两个用例通过（测试用 token 由 `test_support` 直接写 `mp_auth.access_token`）
  - Bearer 与设备会话配对签发。受限 PG17 测试覆盖成功、缺 scope、账号不匹配及小程序无宿主授权。实际 Auth 进程返回 HTTP 200，0129 回滚和重放通过。见 [签发与认证记录](../../../docs/bugfix/BugFix-20261127-im-oauth-user-credentials.md)。
- [x] 3.6 实现失败关闭条件：未绑定用户 3801 `account_not_bound`、设备 / 会话吊销 3414、宿主未开通 3800 `host_not_enabled`、租户禁用 `im.session` 3801 `tenant_disabled`、租户封禁 1301；验证 `rstest` 表驱动 5 个 case 全绿且失败时 `user_map` 无新行
  - 受限 PostgreSQL 17.12 下五种 HTTP 拒绝均通过，未分配用户、设备或会话引用。0128 往返验证通过。见 [验收记录](../../../docs/bugfix/BugFix-20261127-im-credential-tenant-suspension.md)。
- [x] 3.7 以 `PlatformSessionAuthenticator` 替换 `BackendSessionAuthenticator`（design D4）：认证与 resume 均检查 `device_session` / `access_token` 未吊销未过期，存储故障返回 `UNAVAILABLE` 1000ms；验证 `wire2_auth` 单测与握手集成测试（Noise_XK、过期 token 被拒）通过
  - 已配置平台密钥的网关通过两种平台授权的首连、重认证、持久化恢复、过期后关闭和撤销验证。旧 JWT 与旧节点保存的恢复令牌均被拒绝。存储故障返回 1000ms 重试提示。36 项单测与集成回归通过。见 [切换验收](../../../docs/bugfix/BugFix-20261128-im-wire2-platform-authority-cutover.md)。
- [x] 3.8 从 `MethodRegistry` 移除上游注册 / 登录 / 验证码 / passkey / Web token 入口，更新 `rpc_stub_inventory_contract_test` 清单快照；验证 `auth.signUp` 返回 `METHOD_NOT_SUPPORTED` 且平台终端用户及 IM 映射行数不变
  - 真库网关的 27 个退役编号全部返回 12，三个账号表行数保持原值。认证单测、清单、消息同步、路由和原生 SDK 登出共 80 项通过。见 [退役验收](../../../docs/bugfix/BugFix-20261128-im-retired-auth-rpcs.md)。
- [x] 3.9 在 `docs/` 运维手册补 `enable-host`、`IM_CREDENTIAL_TTL_SECS`、`JWT_SECRET_IM` 配置说明；验证文档中的命令在本地 compose `--profile im` 下按原样执行成功
  - 2026-11-28 按运维手册命令启动独立 Compose 项目的 PG17、Redis、NATS，三者健康。应用 84 个 core/IM 迁移，受限登录通过迁移检查，两次 `enable-host` 都得到 `hosts_im_runbook:sandbox:2`，使用 600 秒 TTL 和开发 KMS 信封的 Auth 进程返回 HTTP 200。命令序列退出 0。

## 4. 收发、同步与集群（第 6–10 周，BE3）

- [x] 4.1 用 `mp-im-protocol` 客户端编写集成测试夹具（两个宿主用户各自换凭据并连接）；验证 `should_deliver_text_when_both_users_online` 通过
  - 2026-11-28 PG17 夹具经正式 OAuth 路由给同一宿主的两名用户分别签发设备证明绑定凭据。两个真实 Noise_XK 会话完成首次同步后发送明文私聊，生产事件消费者通过 Wire2 推送给接收端。校验两个账号和设备 ID 不同、发送回执有效、接收端的正文及发送方标识一致。加入 CI 的 IM PostgreSQL 合同。
- [x] 4.2 补 `client_message_id` 幂等、跨 `im_app_id` 发送拒绝、`encryption_mode≠0` 拒绝三条用例；验证全绿
  - 2026-11-27 PG17 验证旧版 `client_message_id` 在同事务去重并写 outbox。真实 Noise 网关验证 v2 重放返回原回执、显式跨宿主及仅属于其他宿主的账号均被拒。客户端消息对象拒绝模式 1、未知正值和负值。规范发送拒绝含 sealed 的混合批次及带 E2EE 上下文的请求，原 ID 可继续提交明文且 PTS 连续。协议 196 项、PG17 23 项通过。
- [x] 4.3 离线消息与 `pts` 差量：离线 5 条重连补齐、实时推送丢失后缺口补差；验证 `should_catch_up_all_messages_when_reconnect_with_old_pts` 等 2 个用例通过
  - 2026-11-27 真实 Wire2 网关、受限 PG17 和 SQLite 在同一集成夹具执行两个独立场景。重连从原 PTS 补齐五条，重复同步保持五条未读。在线阶段仅省略一条已持久化的接收端推送，下一条触发 SDK 自动补差，PTS 推进两格，公开会话视图显示七条未读。PG17 收发回归 13 项通过。
- [x] 4.4 `ClusterRuntime` 接 `RedisClusterRegistry` 与 Redis pub/sub 节点总线（design D7），键经 `REDIS_KEY_PREFIX` 改写；验证双实例测试 `should_route_message_when_recipient_on_other_node` 通过
  - 2026-11-26 本机 Redis 上独立进程验证同前缀节点共享、不同前缀隔离及显式旧前缀对应的物理键。Redis 发布订阅消息投递仍待实现。
  - Redis 双连接复现并修复健康检查旧快照覆盖心跳。已续报节点、新加入节点和已注销节点保持各自状态，两个实例按分片映射读取新归属。
  - 编译 `redis-cache` 的集群默认选择 Redis。真实 Redis 7.4 进程合同覆盖默认后端、部署前缀、显式物理前缀与显式内存模式。跨节点实时投递继续跟踪。
  - 2026-11-27 IM 集群启动时接入 Redis 推送转发。Redis 7.4 与两个真实协议实例验证源节点的正常 PTS 事件抵达远端套接字、本节点一次投递、无关账号隔离和停机退订。投递测试 7 项、Redis 注册合同及集群测试 38 项通过。
- [x] 4.5 用可推进时钟验证心跳 30s / 可疑 90s / 死亡 150s 与故障转移；验证 `cluster/tests.rs` 迁移用例与新增 failover 用例通过（禁止 `sleep`）
  - 2026-11-26 37 项集群用例通过。虚拟时间每 30 秒观察到本地心跳，远端连续缺失 90 秒后进入可疑，150 秒时确认离线并触发分片接管。原状态、回调和停止用例全部使用可推进时钟。
- [x] 4.6 Redis 不可达降级：就绪检查 `redis=degraded` 不阻塞，跨实例消息靠补差送达；验证故障注入用例通过
  - 2026-11-27 HTTP 进程在 Redis 代理拒绝连接时返回 200 和 `redis=degraded`，代理恢复后同一进程报告 `redis=ok`。两个真实 Wire2 节点在 Redis 故障下共享受限 PG17，接收端重开原 SQLite 设备位置，通过另一节点补齐已提交的消息及 PTS。Redis 启动合同 2 项，PG17 收发与同步 13 项通过。
- [x] 4.7 撤销联动（design D8）：消费 f3 撤销 outbox 事件 → `PUBLISH mp:im:revoke` → 发送 `REVOKED` 关闭连接，另加 30s 兜底扫描；验证 `should_close_connection_within_60s_when_host_session_revoked` 通过。依赖：f3 任务 8.3、9.1、9.3（`revocation_job` 与 `dist.host_sessions.revoke`）
  - 2026-11-28 真库提交宿主会话撤销后，无 Redis 时 35 秒测试窗口内收到加密 `SESSION(REVOKED)` 和 WebSocket 1008。真实 OAuth worker 发布 Redis 回执时，5 秒窗口内收到相同结果。无数据库撤销记录的通知不会关闭连接，另一名同宿主用户继续调用 RPC。PG17 与 Redis 联合合同共 6 项通过。
- [x] 4.8 `ab_im` 租户隔离：未映射 `app_id` 写入拒绝、未设租户 0 行、跨租户 0 行，并为 IM 仓储启用 diesel `Instrumentation` 租户谓词断言；验证 `im_tenant_scope_postgres_contract_test` 扩展用例通过
  - 2026-11-26 对等端和邮箱查询以 `TenantTx` 解析出的同一租户 UUID 补显式谓词。真实受限 PG17 查询由共享 Diesel Instrumentation 契约覆盖。其他 IM 仓储继续跟踪。
  - 旧版会话按宿主解析事务租户，读取、置顶、计数、字段更新和软删除均绑定租户与宿主。受限 PG17 验证真实 SQL、共享会话回退、未映射宿主写拒绝和另一租户记录保留。
  - 旧版协议消息按 ID 读写、元数据合并及双向历史删除都进入宿主所属租户。受限 PG17 审计语句覆盖同 ID 的另一租户、同宿主不同会话和未映射宿主写拒绝。
  - 通话状态仓储与已有 `ab_im` 迁移对齐，以同一事务内的租户和 app 谓词执行状态读取、变更与清理。正向契约使用普通 IM 登录角色。
  - 设备资料仓储在认证租户事务内读写全限定表名。受限 PG17 验证跨租户 0 行及切换 search_path 后的读回。并发写入回执分别返回各自的版本。
  - 2026-11-27 Wire2 首次同步、账号差量、设备收件箱读取与确认复用同一 SQL 审计。在两个租户复用账号和设备编号，验证各自 QTS 与队列独立、无租户读为零行、宿主与租户绑定不符时拒绝。PG17 隔离、同步、收件箱和 P2P 合同共 31 项通过。

## 5. 离线推送（第 7–11 周，BE3）

- [x] 5.1 在 `mp-identity` 实现 `tenant.host_apps.push_credentials.put/delete`（TenantHostAdmin+ 限名下、KMS 信封、`revision`、审计）；验证 L2 写入 / 非名下 1103 / 非法 provider 1001 三用例通过。依赖：f3 任务 4.1（宿主 App）；f1 任务 4.2（生成的 handler trait）
  - 2026-11-27 正式控制台资源使用现有鉴权链和受限 identity PostgreSQL 角色。授权验证包含已分配宿主、同租户管理员、其他宿主 1103、未知通道 1001。开发 KMS 往返、删除后版本连续及审计写入故障回滚已通过。L2 注入控制台令牌验证器，正式控制台登录依赖 F3。
- [x] 5.2 按通道校验凭据字段且任何响应、日志、审计不回显明文；验证缺字段 1001 用例与 `MP_SENTINEL_` 泄漏扫描零命中
  - APNs、FCM 与 Harmony NEXT 服务账号的必填字段验证通过。成功与错误响应、脱敏审计、实际 TRACE 日志没有测试哨兵。Harmony 实际投递由 5.5 跟踪。
- [x] 5.3 `push/provider.rs` 增加 `CredentialSource`，从 `push_credential` 解密读取并按 `revision` 缓存 5 分钟（design D9），APNs / FCM 改用该来源；验证 `push_bridge_delivery_test` 仍绿并新增 revision 失效用例
  - 2026-11-27 迁移 0120 提供按 IM 应用角色执行的窄查询。PG17 验证跨租户和无租户零行、暂停宿主无密文、禁止表直读，并完成 IM 迁移回滚和重放。解封、缓存和提供者接线继续跟踪。
  - PostgreSQL IM 节点的首次投递和重试接入真实 KMS 解封与提供者缓存。同版本复用，替换、删除和重配立即切换。APNs 和 FCM 使用宿主凭据，历史映射可通过进程配置投递。宿主供应商调用前过滤正文、发件人和会话名称。凭据合同 11 项、Redis 推送桥 7 项、指标和重试 9 项、装配合同 1 项通过。
- [x] 5.4 `account.registerDevice` / `unregisterDevice` 绑定 `im_user_id`、`im_device_id`、租户并覆盖旧 token；验证覆盖与未认证拒绝两用例通过
  - PostgreSQL 原生仓储接入同设备原子换绑。新端点、旧关系移除和失效 outbox 在同一租户事务提交。0123 增加旧端点查找索引。生产 RPC 装配和未认证请求验收继续推进。
  - PostgreSQL 验收装配接入真实 Wire2 处理器。0124 核验当前活跃授权与同设备账号，登记复用原生换绑且解绑只撤销当前账号。公开路由依照 RPC 清单继续跟踪其他数据库与原生、WASM SDK 的验收。
  - Rust SDK 经 WebSocket 在受限 PostgreSQL 完成单一账号的令牌登记、换绑及登出解绑。验证新令牌密文、刷新授权撤销和本地待发请求清理。宿主多账号、各端绑定及终态验收继续推进。
  - 2026-11-27 确认公开验收范围为 PostgreSQL、ScyllaDB、原生 SDK 和 WASM 运行时。按平台设备令牌验收记录逐项核对，全部通过后公开装配两个 RPC。
  - ScyllaDB 单个物理令牌的最终解绑、版本续接及历史最高版本回读通过真库合同。跨令牌换绑通过 ScyllaDB 真库仓储合同，覆盖设备槽位、旧账号关系清理和单一当前投递引用。清理中断后按原物理版本修复密钥引用，保留重新登记后的有效引用。真实 ScyllaDB 与 Wire2 v2 WebSocket 通过登记、幂等、换绑、解绑和拒绝未授权。原生 `ImClient` 和 Dart 宿主在 PostgreSQL Wire2 通过单账号登记、换绑和退出解绑。多账号宿主生命周期和 WASM 运行时继续验收。
  - 原生和 Dart 在受限 PostgreSQL 的真实 Wire2 连接通过顺序多账号生命周期。同一令牌可在第二个账号加入后更新关系。另一个账号换绑后，先退出的账号仍可解绑；最后退出的账号可移除继承且未主动登记的令牌。继续验证登记与退出并发时的跨请求收敛，以及 WASM 运行时。
  - 换绑在账号退出前读取旧授权、退出后写入时，共享登记会在回执前复核并移除过期关系。继续验证换绑在退出请求间隙内完成与进程中断恢复，以及 WASM 运行时。
  - 撤销授权后再次按当前账号和设备清理端点，覆盖另一个账号在解绑和撤销授权之间完成换绑。继续跟踪进程中断后的清理恢复与 WASM 运行时。
  - PostgreSQL 和 ScyllaDB 真库验证会话 outbox 恢复授权撤销提交后的推送解绑，并在重试时保护同一设备的重新登录。登记写入后的进程中断恢复和 WASM 继续验收。
  - PostgreSQL 和 ScyllaDB 真库验证登记写入后中断的恢复。端点 outbox 在确认前按版本复核账号，且共享总线故障时保留待广播事件。平台登记、换绑和解绑的原生 SDK 验收通过，WASM 运行时与公开 RPC 装配待完成。
  - Chrome 加载 wasm-bindgen Web SDK，经真实 Wire2 v2 与受限 PostgreSQL 验证双账号登记、换绑、逐账号退出和重复退出。四项平台门禁通过，公开 RPC 装配待完成。
  - 2026-11-27 正式网关按平台验收清单接管两个 RPC。PostgreSQL 17.12、ScyllaDB 5.4.9、原生 SDK、Dart FFI 和 Chrome WASM 通过正式注册路径。Vault 暂停时登记返回可重试 503、保留原端点，解绑与退出仍成功。正向生成和单门禁挂起的回退均已核对。见 [公开验收记录](../../../docs/bugfix/BugFix-20261127-im-public-device-token-rpcs.md)。
- [x] 5.5 新写 `push/harmony.rs`，为 HarmonyOS NEXT/5.x 调用 Push Kit v3，以服务账号签名并缓存 JWT。验证 `harmony_push_contract_test` 回放成功、401 刷新和设备 token 失效响应
  - 2026-11-27 五项本地 HTTP 回放验证 PS256 请求、401 后刷新一次、第二次拒绝、到期前五分钟边界和 `80300007`。受限 PG17 从相同宿主配置解封服务账号并装配提供者。设备令牌类型 13 纳入既有校验。推送模块 75 项、设备登记与持久化 25 项、宿主合同 13 项、Redis 推送桥 7 项和指标 9 项通过。真机送达由 8.2 跟踪。
- [x] 5.6 离线判定只对无在线连接的设备生成推送任务，载荷 `{type:"im", session_ref, unread}` 不含正文；验证“一在线一离线”用例与载荷断言通过
  - 单实例已接设备级在线判定，定向与广播回归覆盖同账号 A 在线、B 离线。Redis 路径现读取共享注册表并合并各节点实时状态。Redis 双节点验证远端 A 收到 WebSocket 消息、只有离线 B 收到外推。登记节点缺少响应时跳过这次外推判定。
  - 普通明文 V2 私聊使用用户确认的 `conv_…` 引用和当前会话未读数。真实 PG17 经原生加密令牌仓储验证发送人、其他宿主和租户端点被排除。首次 503 后持久队列用账号 PTS 重建相同会话引用，并跳过已读消息。
  - Redis 双节点验证目标端点首次 503 后在另一节点重新上线，重试以 `device_online` 结束。无法确认在线视图时按现有上限和退避处理。
  - NATS 与 Redis 双节点验证广播、共享 JetStream 消费组、独立组和事件重投。每个在线设备每次实时投递接收一份通知，已确认的离线端点只触发一次供应商调用。缺少共享在线视图时仍可实时投递。
  - 受限 PG17 和真实 Wire2 验证收件人重连后能用供应商载荷中的 `session_ref` 打开私聊。10 号可选字段兼容旧 peer 选择，其他账号、宿主和租户查询为空。Rust SDK 返回 `DialogId`。三端宿主通知点击与送达继续由 8.2 验收。
- [x] 5.7 失败分类：暂时性失败重试 3 次（基数 60s 指数退避）、token 失效删除、凭据被拒计数 `mp_im_push_credential_invalid_total{provider}` 并站内信通知 TenantHostAdmin；验证三条用例通过（可推进时钟）
  - 首次投递与重试区分供应商凭据拒绝、无效设备令牌和暂时故障。暂时失败在 PostgreSQL 按 60、120、240 秒推进并去重。受限数据库登录通过迁移表检查，重试事务临时进入 `ab_im_worker`。APNs 410 回放通过，首次投递和重试均验证无效端点从后续解析中移除且没有到期重试。
  - 凭据拒绝记终态和供应商指标，并按发送时的宿主凭据版本写入管理员站内信。租户控制台合同覆盖未读列表、空页总数、按 ID 和全部标记已读、重复标记，以及租户、账号和控制台面隔离。测试采用真实 PG17 和控制台令牌验证器夹具，正式登录依赖 F3。
- [x] 5.8 设备推送 token 租户隔离共有用例；验证跨租户 0 行
  - 2026-11-27 通过正式仓储给两个已映射宿主写入相同测试 token 摘要和账号、设备号。受限 PG17 角色在两侧验证令牌、设备绑定、锁及 outbox 的本租户可见性，跨租户读和删除均为零行，无租户时读为零行。隔离与仓储重启合同共 10 项通过。

## 6. G3 闸口：协议服务可连（第 9–10 周，BE3）

- [ ] 6.1 staging 部署 `MP_ROLE=im` 2 副本（compose `--profile im` 与 k8s Deployment），8081 经 WSS 暴露，就绪检查含 `im`；验证 `/api/v1/health/ready` 200 且 `checks.im` 通过
  - 2026-11-28 使用受限 PostgreSQL 登录启动完整 IM 网关时，`device_ids` 和 `protocol_id_allocators` 的旧启动 DDL 尝试写入 `public` 并被拒绝。切换内存协议存储后，分配器 DDL 仍阻止启动，日志也记录了 `public.billing_quotas` 的 DDL 权限错误。预发前须完成基于迁移的受限启动，并以真实进程验证。
  - 2026-11-28 修复迁移后启动和 Rustls 提供者选择。Compose 中两真实网关用无 schema `CREATE` 权限的 PG17 登录启动，HTTPS 就绪 200 且 `checks.im=ok`，两端均完成 WSS 101。错误 Updates `search_path` 返回 503。两副本、8081 Service 和 TLS Ingress 的 Kubernetes 清单已渲染校验。实际预发仍待 Kubernetes 上下文、镜像与非本地 KMS。
- [ ] 6.2 G3 检查：在 staging 以种子宿主的设备会话调用 `oauth.im.credentials`，用协议客户端完成 Noise_XK 握手、认证并收发一条消息；验证检查脚本 `scripts/gates/g3-im.sh` 退出码 0 并附运行记录。依赖：f3 任务 12.2、12.3、13.3（启动检查与种子，G3 同期交付）
  - 本地真实 WSS 关闭合同复现 Actix worker 退出时丢失恢复快照。协议服务现负责执行断开清理，HTTP worker 停止后可等待 PG17 提交快照。预发 G3 回执继续跟踪。
  - `scripts/gates/g3-im.sh` 已实现。受限 PG17、本地真实 OAuth 与 WSS 网关用两个种子设备验证凭据交换、Noise XK、发送回执、收件方回调及历史。脚本正常时输出 JSON，复用同一设备会话时退出 1 且标准输出为空。实际 staging 仍待环境与种子设备会话。

## 7. P2P 服务端（第 9–12 周，BE3）

- [x] 7.1 新增 `ab_im_p2p` 迁移（design D3）：`ab_im.p2p_peers`、`ab_im.p2p_mailbox_items` 带 `tenant_id`、`derive_tenant_id` 触发器与 RLS；P2P SQL 门禁只允许 `db/migrations/im/`；验证 `p2p_mailbox_schema_contract_test` 与 RLS 共有用例通过。依赖：任务 1.3
  - 2026-11-25 PG17 通过仓储、RLS 与旧数据升级合同，迁移锁覆盖 76 个 SQL 文件。应用角色在未设置租户、查询其他租户时均看不到对等端和邮箱数据。
- [x] 7.2 `p2p.peerRegister` 校验设备证书（签名、有效期、在线状态 `valid`、主体与连接一致）及 `endpoint_sig`；验证有效注册、签名无效、冒用证书三用例通过。依赖：f3 任务 10.1、10.2（设备证书签发与校验）
  - 2026-11-26 协议请求追加 `device_cert` 与 `endpoint_sig`。方法号、字段编号和旧请求的解码兼容均通过 wire 契约。
  - 受限 PG17 IM 角色贯通网关注册与持久化。有效证明可注册并查询。缺证明、错签、跨宿主或租户、冒用、过期与 R4 吊销均拒绝写入。
- [x] 7.3 发现范围：只返回同租户同 `im_app_id` 对等端并标注 `same_user`，过期记录不可见，租户禁用 `p2p` 拒绝；验证对应 4 个用例通过
  - 2026-11-26 对等端 RPC 从网关认证连接取得 app。显式传入另一个 app 时，列表、端点查询与注销均在访问仓储之前拒绝。
  - 注册、列表和端点查询都读取实时 P2P 禁用策略。缓存仍为 valid 时停用也拒绝，恢复后已存在的在线记录可以查询。
  - 合同覆盖同 app 不同账号、其他 app 不可见、两种 `same_user`、到期隐藏和非法 TTL。PG17 以受限 IM 角色验证真实持久化结果。
- [x] 7.4 信令经协议服务转发并在转发前查询双方证书状态，信令 TTL 60s、状态保留 24h，离线目标入邮箱；验证 `p2p_call_handler_test` 扩展的 ringing / rejected / revoked / 过期用例通过
  - 2026-11-26 离线信令的 60 秒有效期从服务端接收时起算。邮箱拉取验证到期前 1 毫秒可见，到期时隐藏。双方证书检查和在线交付继续跟踪。
  - 平台认证连接的通话 app 从网关上下文取得。请求指定其他 app 在访问邮箱前拒绝，省略 app 使用连接实际范围。
  - 多设备离线邀请一次写入邮箱。后续任一目标账号超额时，已构造的邀请全部撤回。校验双方证书与在线交付继续跟踪。
  - PG17 平台 worker 默认按 24 小时保留期清理含正数宿主在内的 app。受限登录通过租约分两批删去两个正数 app 的 1,001 条过期记录，保留边界记录。显式 app 及停用设置继续生效。
  - 2026-11-28 注册时保存已验证证书，证书生命周期独立于设备发现。发起、应答、发送信令、拒绝与挂断在投递前逐设备查主库。通用邮箱拒绝通话保留类型，专用通话信令写入 SDK 可解码的协议封装。
  - 同网关通过已认证 Wire2 连接定向发送。真实双用户验证在线邀请、`ringing`、拒绝和挂断通知，以及目标断开后的邮箱回退。
  - 在同一 Redis 集群命名空间中，跨网关只接受目标连接实际入队的回执。探测与实际投递分别关联请求，超过时限转入邮箱。
  - 拒绝和挂断与每个设备的邮箱通知在同一租户事务提交。受限 PG17 验证配额失败回滚，真实 Wire2 重连验证 SDK 先保存终态再确认删除。旧客户端拉取时按能力过滤。通话回归验证终态在 60 秒边界过期，以及请求排队时保留状态时间顺序。 [验收记录](../../../docs/bugfix/BugFix-20261128-p2p-offline-terminal.md)
- [x] 7.5 `p2p.callGetIceServers` 读取 `P2P_CALL_*` 配置，未配 TURN 时清空凭据；验证 sanitized 用例通过
  - 2026-11-25 以认证 RPC 验证空地址及空白分隔符会清空 TURN 凭据，异常 TTL 回退到 600 秒。调用合同 18 项通过。
- [x] 7.6 邮箱：`mailboxPutBatch` 配额（每账号默认 100 MiB）、`mailboxPull` 默认 100 上限 500、`mailboxAckDelete` 至少一次语义、只能拉本设备、过期清理；验证 5 个用例通过
  - 2026-11-26 邮箱 RPC 验证默认 100、上限 500、确认后的重投及设备权限码。平台写入核对发送设备与 app。受限 PG17 应用角色的并发写入证明账号按 100 MiB 原子计费，超额回滚整批，重复写入按替换后大小计费。
  - PG17 worker 登录角色以真实租约跑完两个批次，跨两个租户删掉 1,001 条过期记录，保留各自未过期记录。平台清理 RPC 的未来截止时间被限制在服务端当前时间。邮箱与通话 36 项通过。
  - 批量确认直接返回本次事务删除的 ID。PG17 行锁同步两个真实确认 RPC，验证一方返回已删除，另一方返回未命中。重复请求 ID 按首次出现顺序处理。
- [x] 7.7 证书 / 设备吊销 60s 内删除对等端并向同宿主在线设备推送失效事件，之后注册与邮箱写入被拒；验证 `should_remove_peer_within_60s_when_cert_revoked` 通过。依赖：f3 任务 10.3（证书状态查询）
  - 2026-11-26 PG17 平台邮箱写入在事务内校验当前发送方设备、租户绑定及 P2P 策略。R4 吊销与邮箱写入竞争真实数据库行锁，吊销提交后写入拒绝。对等端定时删除、失效推送及证书失效继续跟踪。
  - `p2p_peer_revocation` 以 30 秒空闲间隔运行。受限 PG17 worker 通过租约删除了 R4 已吊销设备的记录，保留活跃设备及不同宿主的记录，`peerList` 同步收敛。在线失效推送和证书级撤销继续跟踪。
  - R4 清理事务同时生成短期失效事件。PG17 验证同 app 可按游标读取，其他 app 无事件。协议层使用现有 `UpdateP2pPeerExpired`，同设备、同账号的另一个 app 连接及文件传输连接均不收到。证书级撤销继续跟踪。
  - 复用已缓存有效状态的原证书时，R4 之后的新注册由实时设备绑定直接拒绝。受限 PG17 回归同时检查原证明及新序列号证明。
  - 2026-11-28 设备行仍为 active 时更换公钥，旧证书注册和邮箱写入在清理前即返回 2。正常轮询在 30.93 秒内移除旧端点并让同宿主 Wire2 设备收到事件。设备换取新证书后可恢复注册与邮箱写入。 [验收记录](../../../docs/bugfix/BugFix-20261128-p2p-certificate-revocation.md)
- [x] 7.8 移植上游 8 个 P2P 测试（`p2p_call_handler_test`、`p2p_mailbox_{handler,memory,postgres,quota_cleanup,schema_contract}_test`、`p2p_peer_{handler,memory}_test`），由 `im` 门控；验证全绿
  - 2026-11-25 真实 PG17 上严格执行全部 8 个目标，32 项通过，失败和跳过均为 0。PostgreSQL 仓储目标同时声明 `diesel-backend`。
  - 2026-11-29 邮箱内存和配额清理目标随领域模块移至 `mp-im/server`，两目标共 6 项通过。服务端邮箱 RPC 和 PG17 仓储两目标共 14 项复跑通过。
  - 2026-11-29 对等端内存目标移至 `mp-im/server`，4 项通过。通话与对等端 RPC、PG17 仓储和证书合同共 38 项通过。实际 Noise 连接的两名用户完成在线邀请及拒绝。

## 8. 与 C1 联调与 G4 闸口（第 11–14 周，BE3 + C1）

- [ ] 8.1 IM 端到端：两个宿主 demo 用户经 `AppSession.im()` 换凭据、连接、互发消息、断线重连补齐；验证联调脚本记录两端收发日志且无缺口。依赖：f6 任务 9.5；任务 6.2
  - 两名 `seed sample-app --with-im` 种子用户使用 Rust `AppSession.im()` 完成实际 OAuth 换凭据、本地 WSS 互发及 5 条离线消息补齐。SQLite 在历史读取前已持久化消息和游标。宿主演示及预发联调日志继续验收。
  - 本地两账号验收加入实际 WSS 断链及 Wire2 恢复。当收件端报告 `CaughtUp` 时直接读取 SQLite，核对五条连续消息和 PTS 差值。`APP_IM_RESUME_DIFFERENCE_PASS` 记录两端在线互发、补齐数量及 PTS 差值。正式预发和宿主联调继续跟踪。
  - 本机 Auth、PG17 与 WSS 支撑 API 34 Android 模拟器的双宿主联调。通过生成绑定核对两次在线发送、五条离线消息回调及历史位置。正式预发继续验收。 [Android 合同](../../../docs/detailed-design/sdk/bindings.md#android-私聊实库合同)
- [ ] 8.2 离线推送真机：iOS、Android（FCM）、Harmony 三台设备离线时收到通知，写入到通知 p95 ≤ 10s；验证真机测试记录（含截图与时间戳）入库。依赖：f6 任务 9.7；f7 任务 3.2–3.5、11.1（四端 demo 宿主）
- [ ] 8.3 P2P 端到端：两台原生设备完成证书认证直连并收发、一端离线时走邮箱并在上线后同步、中继抓包无明文；验证联调记录与抓包文件入库。依赖：f6 任务 10.5
- [ ] 8.4 性能基线：单 `im` 实例 1 万长连接、消息端到端 p95 延迟、推送入队延迟，用 k6 / 协议压测客户端记录到 `perf/baseline/im.json`；验证文件生成并在 PR 中评审
- [ ] 8.5 G4 闸口：两个宿主用户经平台身份完成 IM 收发、推送送达、P2P 直连（F 退出标准第 7 条），24 个上游测试与 P2P 测试在 CI 全绿；验证 G4 检查表 f5 项全部勾选并附证据链接。依赖：f6 任务 12.1、12.2、12.3
- [x] 8.6 为种子工具增加 `seed sample-app --with-im`：在种子租户上调用 `im enable-host` 并创建两个演示宿主用户；验证重复执行幂等、两个用户可直接用于任务 8.1–8.3。依赖：f3 任务 13.1、13.2（种子工具，第 10 周）；本任务 3.2
  - 2026-11-28 实际 CLI 复用 production 宿主开通和用户映射。PG17 验证复跑后仍为一条映射、两个用户、零条预签发宿主会话。两名种子用户分别完成宿主会话、设备绑定、带设备签名的 OAuth 换凭据及真实 Wire2 认证。原生和真机的完整联调由 8.1–8.3 继续跟踪。
## 9. 消息信封 v2 补充设计接入

- [x] 9.1 追加信封与收件箱核心 wire 定义、三条方法号、五个更新字段，验证旧版描述符和双向编码兼容
- [x] 9.2 接入同步响应扩展并验证启用前的请求行为。旧客户端沿用原同步契约，默认连接不协商 v2
  - 2026-11-26 三个信封方法加入编译目录。网关认证、写操作标记和启用前的 501 行为由同一目录驱动，信封及历史清单契约 14 项通过。
- [x] 9.3 追加租户和设备隔离的 `qts`、`seq` 持久化与同步游标，接入 `getState` 首次同步及断连续拉、确认
  - PG17 首次同步仓储读取同宿主同账号 `seq` 和该设备 `acked_qts`，在同一租户事务写授权基线。64 位游标、设备隔离、授权恢复、账号差量和收件箱回归共 5 项通过。协议入口继续跟踪。
  - `updates.getState` 响应新增字段 2 `sync_state`。旧响应字节和旧解码器通过兼容验证，v2 字段保留 64 位游标。接入协商后才发送新字段。
  - 同一认证主连接在 v2 状态响应成功入队后初始化已投递 `qts`。旧响应、异 app 及不合法位置都不会初始化。重复响应保留已由收件箱推进的值。
  - 首次同步仓储也读取宿主和账号分区的持久 `pts`。PG17 验证三个位置均保留 64 位，另一个宿主和账号的计数不进入响应。同步、收件箱与现有 PostgreSQL updates 后端共 14 项通过。
  - 正式 `updates.getState` 处理器已接入该仓储。PG17 与真实 Noise 握手验证同设备新旧连接的基线和响应隔离。v2 存储不可用返回 503，未协商连接沿用旧响应。续拉和确认 RPC 继续跟踪。
  - RPC 上下文读取本认证主连接的已投递 `qts`，同设备的其他连接各自保持独立位置。真实握手覆盖 64 位值、未同步位置和同设备新旧连接。
  - `messages.getInbox` 通过现有目录接入 PG17。真实 Noise 握手加 RPC 分发验证同步前 428、旧客户端 501、64 位分页及超前游标 400。确认和差量入口继续跟踪。
  - `messages.ackInbox` 通过同一目录使用当前主连接的已投递位置。PG17 验证过早确认返回 400，合法确认删除一条，重试返回 0，后续条目仍可读取。`getDifference` 继续跟踪。
  - `updates.getDifference` 追加 64 位 `from_state` 和 `sync_state`。旧响应字节保持一致。差量执行接入前，显式 v2 请求返回 501。SDK 同步回归和 WASM 构建已验证。
  - PG17 账号 PTS 差量仓储验证 64 位分页、租户和宿主范围、队列头上界及历史缺口。同步、收件箱与 PostgreSQL updates 后端共 16 项通过。三个队列的组合与差量 RPC 继续跟踪。
  - PG17 在同一只读快照组合 PTS、SEQ、QTS，验证授权重连、新授权基线、超前队列优先级和恢复使用 `acked_qts`。同步、收件箱与 PostgreSQL updates 后端 17 项通过。差量 RPC 和连接投递进展继续跟踪。
  - 正式 `updates.getDifference` 使用 IM PostgreSQL 池服务已协商连接。真实 Noise 和 PG17 验证 64 位分片、末页、空页、快照恢复、超前错误明细及历史请求兼容。18 项定向回归通过，响应入队后的投递位置和并发保护继续跟踪。
  - `getDifference` 成功响应入队后推进本认证主连接的 64 位 QTS。协议全目标 527 项通过，验证旧请求、失败响应、其他宿主与同设备其他连接的隔离，并验证较低的快照恢复位置保持当前位置。连接并发保护继续跟踪。
  - 两条 RPC 分发路径共用当前认证连接的差量槽。PG17 持锁验证同连接重叠返回 409、无效请求优先返回 400、同设备的其他连接独立执行，以及完成后可重试。定向回归 19 项通过。
  - `getState` 和 `getDifference` 成功时按授权刷新 `last_seen_at`。PG17 验证一小时写入上限、首次基线时间保留、其他授权隔离和失败请求不刷新。定向回归 20 项通过。
  - v2 实时推送使用独立连接闸门。`getState` 在位置查询前打开，`getDifference` 先确认授权基线再打开，然后建立差量快照。PG17 锁交错和真实 Noise 推送验证 64 位 QTS 无缺口、缺少基线保持关闭、旧连接和同设备其他连接行为独立。定向回归 21 项通过。
  - 正式 v2 WebSocket 完成认证后为 `Pending`。普通和流式 RPC 在同一注册表规则下选择角色。真实 WebSocket 验证首个文件 RPC 与非文件流选定角色、冲突拒绝 403 及旧版登记兼容。
  - 同节点 v2 WebSocket 恢复重建角色与实时闸门。真实连接验证媒体角色、未同步连接回到 `Pending`、已同步主连接继续接收推送及重放后续编号，新连接已投递 QTS 为空。跨节点恢复和持续在线的活跃刷新继续跟踪。
  - v2 凭证认证按完整授权范围补齐同步会话行。正式 WebSocket 和受限 PG17 验证同一授权凭证重连保留时间、媒体请求保留旧记录、普通及流式 RPC 首次选定主连接时按小时刷新，以及同设备其他授权保持独立。
  - 协议节点每小时分批刷新可推送 v2 主连接。真实 Noise 登记和受限 PG17 验证跨租户 502 条授权、同登录多连接、一天阈值、角色隔离和停机后的行状态。跨节点恢复继续跟踪。
  - 迁移 0114 和协议网关接入跨节点恢复。两个独立 WebSocket 服务实例用受限 PG17 验证并发兑换只有一方成功、错误应用和设备无法取回、令牌过期、角色恢复、推送重放及独立的已投递 QTS。补充设计 §6.6 的首次同步 `DeviceReady` 可靠入队仍待接入。
  - 迁移 0115 将 `im.device_ready` 与一次授权的首次基线原子入队。受限 PG17 验证写入失败保留同步响应、并发重试只入队一次、不同授权和旧客户端独立。正式 WebSocket 在响应入队后释放同一任务，领取器按资格和优先级工作。节点启动时的钩子注册和任务消费接线继续跟踪。
  - 启用 IM 的平台 worker 接入 `DeviceReady` 消费。PG17 租约回归验证类型隔离、遗留任务恢复、按注册顺序重试、每授权的幂等持久副作用和补充设计的欢迎消息键。T-P2-02 的实际明文发送及客户端 PTS 合并验收继续跟踪。
  - T-P2-02 的历史路径接通明文私聊 `messages.getHistory`。受限 `ab_im_app` 读取真实旧版发送记录，验证双向私聊、跨租户和同租户其他对话隔离、墓碑过滤及分页。会话列表与差量和推送的联合验收继续跟踪。
  - T-P2-02 的实时投递入口按事件宿主路由账号广播和指定设备推送。设备的 Wire2 `msg_id` 和 `messages.msgsAck` 语义沿用原协议。实际欢迎消息通过该入口和差量合并的验收继续跟踪。
  - T-P2-02 的 `messages.getDialogs` 路径通过受限 PG17 验收。非默认宿主的明文欢迎消息可以作为收件人私聊的顶部消息读出。文件夹和没有快照的旧消息同样按请求宿主读取。
  - T-P2-02 服务端联合验收串起 Wire2 登录、首次同步、租约 worker、旧版明文发送、出站推送和差量。同步前的消息只从会话列表和历史读取。同步后的推送和差量携带同一条消息，账号 PTS 恰好前进 1。同授权重试复用消息，同设备的新授权独立触发。SDK 本地合并继续跟踪。
  - 当前 SDK 的 SQLite 回归覆盖欢迎消息差量与延迟推送重叠。恢复请求带已存 SEQ，过滤已由差量写入的消息，仍应用同包的新消息和独立的新 SEQ。位置持久化加宽、v2 协商与原子应用由 9.5 跟踪。
  - Wire2 连接通过宿主租户事务写入迁移完成的设备资料表。PG17 受限角色和实际 SDK 重连验证宿主账号 `online`、`offline`、`online` 的持久记录。另一租户读取该设备返回零行。
  - SDK 的 SQLite、Redb 和 WASM 按认证设备独立保存已应用及已确认 QTS。真实 Noise 验证开放设备更新、稀疏覆盖、同轮续页、重开从确认位置请求和游标失败回滚。
  - 达到批量阈值后 SDK 在末片提交时确认设备收件箱，三个本地存储仅在成功回执后单调推进确认位置。真实 Noise 覆盖两片和 503。PG17 与 SDK 验证 64 位确认和仅清理当前设备。
  - 未满批的差量条目从首次提交起默认等五秒，末片提交后由实时接收循环确认。临时故障间隔重试一次。Noise 验证重试成功前确认位置不变，PG17 验证仅两条记录的默认间隔。取件及其他 QTS 载荷继续跟踪。
  - 确认超出连接已投递位置时，SDK 从持久确认位置读一页，确认上限取该页覆盖与本地应用中的较小值。同一链路第二次拒绝后暂停确认，账号差量继续。取件与账号基线、差量共用网络调用槽。实时缺口取件、同步错误事件和其他 QTS 载荷继续跟踪。
  - `UpdateQts` 由宿主、账号、设备限定的 v2 推送入口发送。Noise 验证旧连接、错误宿主、同步前和账号广播隔离，发送失败保留已投递位置。真实网关与 PG17 验证推送后可确认该设备位置。
  - SDK 在已完成首次差量的认证链路合并连续实时 QTS，与同包消息、状态和确认基线原子落库。重复位置不计数，跨包累计触发确认。Noise 验证混合包回滚，实际网关验证低流量自动确认。实时缺口取件和其他载荷继续跟踪。
  - 实时设备缺口默认等待 1,500 毫秒，仍未补齐时从应用位置专门取件并按覆盖位置分页。原子落库及其确认沿用现有设备范围。Noise 验证同包 PTS 在取件回包前可提交、两页覆盖和累计确认。
  - 等待期内按链路保留可跳过的开放设备位置，前置位置补齐后顺序提交并取消取件。重复位置去重，超出缓冲上限走持久确认位置的账号差量。
  - 设备取件在途期间继续提交 PTS 与 SEQ，暂存实时 QTS。末片提交后回放尚未覆盖的连续尾部，确认只计入已提交位置。Noise 验证挂起回包期间的隔离、末片回放和单次确认。
  - 临时取件失败复用账号同步退避，从当前设备应用位置重试。Noise 验证连续两次 503 的请求位置、等待时间和成功后的单次确认。设备位置超前恢复、同步错误事件及其他设备载荷继续跟踪。
  - 为 `messages.getInbox` 的 `SYNC_POSITION_AHEAD` 补充认证设备的队列名、请求位置和权威队列头，复用差量的十进制字符串格式。PG17 合同验证范围错误保留该连接已投递位置。SDK 的持久游标复位继续跟踪。
  - 账号差量报告设备位置超前时，SDK 核对请求 QTS 并按认证范围原子复位应用与确认位置。Noise 验证保留同账号其他设备、同链路按新游标续拉及提交失败回滚。
  - 实时设备取件报告位置超前时，复用原子复位并在同一轮从权威队列头再读。Noise 验证旧设备缓冲清理、同包 PTS 保留和单次复位事件。
  - 确认修复取件报告设备超前时，在同一确认槽原子复位并从新设备头再读。Noise 验证清除旧确认目标、保留账号进展和复位事件。重复超前错误状态及设备缺口持久记录继续跟踪。
  - 每条认证链路首次确认超出投递范围时发布非致命 `sync_error`，然后进行取件修复。Noise 验证重试成功或再失败仅通知一次，Web 和 FFI 使用 `ack_beyond_delivered` 原因。
  - 账号差量在同一链路第二次收到匹配请求的 QTS 超前报告时暂停同步。Noise 验证只复位一次、应用收到致命事件及同链路第三次触发不发送请求。实时取件与确认修复重发收到第二次报告继续跟踪。
  - 实时取件与确认修复的重发回包复用同一守卫。Noise 验证两个入口都保留第一次持久复位、派发致命事件及丢弃停同步后的 SEQ 推送。
  - 2026-11-27 按 D13 明文阶段验收。当前版本通过原生库 1,050 项、真实 Noise 57 项、WASM SQLite 10 项及受限 PostgreSQL 17 三套共 27 项。覆盖首次基线、断连续拉、账号和设备隔离、实时缺口、确认与回执失败。加密条目、密钥库和加密缺口持久记录随 E2EE 阶段交付。
- [x] 9.4 接入单对话的明文 DM 批量发送、幂等与同步事务，验证跨宿主拒绝和失败回滚
  - 文本私聊 `messages.send` 已接入 v2 认证与同步闸门。迁移 0116 将会话头、双方会话列表、信封、原始回执及双方 PTS 放在同一事务。真实 Noise 和受限 PG17 验证整批回放、409 部分重叠与变更内容、拒绝跨宿主、最后一条 PTS 失败后完整回滚及按原序号重试。服务端差量可读回完整信封，新 PUSH 只转发给已协商 v2 的连接。其他 PLAIN 载荷和宿主上线验收继续跟踪。
  - 文本私聊通过实际服务端与 SDK 联合测试。发送经真实 Noise 网关和受限 PostgreSQL 事务，提交后由推送消费器发给已同步设备。
  - 静态位置私聊通过 `messages.send` 使用现有原子事务。实际网关验证在线投递、差量恢复、服务端与 SDK 历史、重传去重及非法位置拒绝。SDK 在本地消息保存位置媒体，规范历史保留原始坐标。其他媒体类型继续跟踪。
  - 迁移 0118 为规范私聊保存回复数及最后注解位置。历史与会话快照读取同一行的完整 64 位注解位置，并兼容原有消息。
  - `messages.send` 支持规范 PLAIN 私聊 `REPLY`。服务端补齐同会话目标身份，原消息计数与回复、回执和双方 PTS 同批提交。真实网关验证 SDK 在线回复、重发及不同目标冲突、缺少目标的 404 和收件 PTS 失败时事务回滚。
  - Rust `AccountSession::messages_send` 提供规范发送和完整回执。真实网关用同一公开方法验证文本、位置、回复、能力投放及 1 至 30 条批次入口。
  - 2026-11-27 在当前迁移上复验 `should_commit_plain_dm_batch_and_read_it_for_both_participants`。覆盖两个参与者、整批重发、部分重叠、跨宿主拒绝、最后一条对端 PTS 失败回滚和完整重试。
- [x] 9.5 接入 SDK 本地消息与游标原子应用，按宿主协商能力，验证新旧客户端共存、宿主启用及关闭
  - wire2 会话句柄保留当前 Noise 握手选中的能力。新旧客户端握手验证可选能力取交集、未提出的能力不生效。宿主开关、RPC 接线与 SDK 本地应用继续跟踪。
  - `im.envelope.v2` 来自当前 wire2 会话。认证绑定后 RPC 上下文读取本连接的协商结果。真实 Noise 握手覆盖同设备的新旧连接隔离和未认证连接。
  - SDK 持久化和内存的账号 PTS、QTS、SEQ、日期使用 64 位整数。现有 SQLite 与 redb 数据可恢复，WASM SQLite 快照按编码版本读取。旧 wire 请求保留 32 位字段定义和完整的 `seq`。协商后的 `from_state` 和消息、游标的原子提交继续跟踪。
  - 普通账号差量在原生 SQLite 和 WASM SQLite 上以单批提交。真实游标写入失败验证消息、会话、缺口和位置会回滚，同页重试后只通知一次。redb 批提交、实时推送与协商后的 v2 差量及设备确认继续跟踪。
  - 默认 redb 后端的普通账号差量使用同一个写事务。真实会话解码失败验证已写入的消息回滚，清除测试故障后同页重试，重新打开后确认消息、会话、缺口和游标一起保存。实时推送及 v2 同步继续跟踪。
  - `UpdatesSyncManager` 的普通实时包复用 SQLite、redb 和 WASM 批事务。游标写入或会话读取失败后原包可重试，成功提交才派发事件。后续接入实际 v2 Wire2 接收循环、验证请求在途时的推送交错与设备确认。
  - 暂停测试 RPC 的 SQLite 回归证实实时推送可在差量在途时提交。晚到的降位页及 `TooLong` 页从已提交位置重新查询，保留缓存与通知去重。实际 Wire2 接收循环和设备确认继续跟踪。
  - Rust SDK 已通过真实 WebSocket Noise 握手和测试 RPC 服务验证连接能力、`getState.sync_state`、完整 `from_state` 及普通明文页原子提交。服务端拒绝能力时使用旧请求。异常页保留基线。
  - 新的 v2 本地游标使用已认证的宿主、账号和设备。两台设备共用一个数据库，分别获得自己的基线并可重开续跑。新授权要求基线时，SDK 完成 `getState` 后从原提交位置续拉。预认证客户端可直接从 `SdkApi::trigger_updates_sync_once` 初始化并同步。宿主开关、实时推送及队列数据应用继续跟踪。
  - 生产 SDK 接收循环收到加密的 Wire2 WAKEUP 后自动请求账号差量。真实 Noise 和 SQLite 验证溢出后从设备游标恢复普通消息。等待中的差量可提交后再补拉，回归校验第二次请求使用前一页的新位置。普通 PUSH 应用及队列确认继续跟踪。
  - SDK 已接收 `UpdateMessage` 形式的普通文本私聊 PUSH。真实 Noise 与 SQLite 验证 64 位 PTS 和超过 2^53 的会话消息序号写入同一事务，游标写入失败时整包回滚并从原位置查询。正式发送服务的 v2 投递、信封差量与更多 PLAIN 内容由 9.4 / 9.5 继续跟踪。
  - SDK 已应用经 `other_updates` 下发的普通文本私聊信封。真实 Noise 和 SQLite 验证 64 位离线消息、混合分片续拉、双设备游标下的本地消息去重及整页回滚。
  - 联合用例通过实际网关与 SDK，验证在线推送、断开后从同一 SQLite 游标补拉、重复补拉保持两条消息及两条未读。收件人的 PostgreSQL PTS 从 `2147483657` 推进到 `2147483659`。用例随 `im_send_atomic_postgres_test` 进入严格 IM 合同套件。
  - 生产启动按 `MP_WIRE2_ENVELOPE_V2_HOSTS` 投放。真实 Noise、PG17 和 SDK 验证启用宿主、同节点未启用宿主、旧客户端、凭据与通道宿主不符以及移除配置后的旧版响应。会话恢复及延迟认证在发送已认证帧之前复核绑定。SDK 旧缓存编号隔离和 SEQ/QTS 队列继续跟踪。
  - SDK 已持久化 `getDifference.state_entries`。真实 Wire2 验证稀疏 64 位 SEQ、设备范围、值、指针和墓碑。状态条目、同页消息及设备游标同批提交，原生 SQLite、redb 与 WASM SQLite 支持。
  - 实时 `UpdateState` 已接入 SDK 和网关 v2 投递闸门。真实 Noise 验证纯状态包、消息与状态混合包、重复位置、缺口补拉和 SQLite 落盘失败回滚。协议回归验证同一设备的旧版连接不接收该更新。
  - 规范私聊的 `messages.toggleDialogPin` 在单个 PG17 事务写入会话置顶和账号 SEQ。实际 Wire2 联合用例覆盖宿主校验、失败回滚、实时状态和差量恢复。其他状态业务写入、状态裁剪、SDK 实体投影和 QTS 应用继续跟踪。
  - SDK 私聊详情和会话分页按已认证设备的 `DialogPinnedState` 生成置顶视图。实时推送和差量提交后派发 `DialogUpdated`。通过 Noise 验证 SQLite 与 redb 的分页顺序、隔离及取消置顶。其他状态实体继续跟踪。
  - 默认文件夹内的规范私聊重排在同一 PostgreSQL 事务提交会话排序、按键合并的 SEQ 和 `PinnedOrderState`。实际 Wire2 联合用例验证交换、合并、强制移除、故障回滚及 SDK 列表恢复。混合会话和规范文件夹继续跟踪。
  - SDK 放行认证 Wire2 v2 默认文件夹的强制空列表。Rust 契约覆盖旧连接、其他文件夹和非强制空列表的拒绝。实际 PG17 和 Wire2 通过 `AccountSession` 清空置顶并补拉状态。WASM 绑定接入同一能力检查。
  - `messages.getDialogs` 的 v2 PLAIN 私聊快照使用 `DialogItem`、完整位置和键集游标。新设备完成首次同步后通过同一认证宿主读取已提交置顶，规范续页支持同毫秒顺序及 64 位顶层消息。旧欢迎消息仍可从首屏的旧投影读取。SDK 快照落库和 Web 投影继续跟踪。
  - `messages.getPeerDialogs` 使用同一 Wire2 私聊快照按请求对端读取，至多 100 项，保留 64 位顶层消息。生产指标包装层转发列表、按对端读取、置顶写入和重排的 Wire2 仓储方法。旧草稿和历史欢迎消息继续通过 `result` 读取。
  - 完整差量后 SDK 读取私聊快照，将已认证范围内的会话和继续游标原子写入 SQLite、redb 与 WASM。现有本地列表和详情读取规范摘要。并发推进 PTS 时重试旧页，置顶用较新的 SEQ，快照保留完整顶层信封。首屏提交后在后台逐页加载，实时推送继续处理，新差量或断线暂停，重连补拉后从已存游标恢复。其他会话类型继续跟踪。
  - `messages.getHistory` 接入 Wire2 PLAIN 私聊的规范会话引用和 64 位分页位置，使用同一只读快照读取会话头及原始信封。现有 Rust `AccountSession` 可直接调用。
  - `SdkApi::get_envelope_history` 在首次同步后优先读取按认证宿主、账号、设备及会话隔离的已确认历史范围。SQLite、redb 与 WASM 持久化规范消息和范围，历史分页与实时、差量、快照的单点记录合并。
  - Web SDK 提供 `MessagingClient.getHistory` 和 TypeScript 声明。宿主主动提出能力且网关选中后使用 Core 首次同步，规范历史按 64 位十进制位置查询并复用缓存。Chrome 测试覆盖启停、输入校验、首次同步和大整数往返。
  - 首次同步后的规范私聊历史可在临时断线时读取已确认范围，缓存缺口返回 `NotConnected`。Wire2 授权绑定宿主、账号和设备，账号替换、显式关闭、登出和撤销终止旧缓存访问。Web 首次同步前绑定宿主 ID。Web 应用页面消费和其他会话类型继续跟踪。
  - PTS 或 SEQ 过期或超前时，在 SQLite、redb 与 WASM 按认证宿主、账号和设备事务清除规范历史、会话与 SEQ 条目，保留 QTS 并保存重建代次。基线、差量和首屏按检查点继续，覆盖断线重开和旧代次页拒绝。其他 SEQ 实体的全量恢复和 QTS 应用继续跟踪。
  - 临时断线后按已认证范围读取提交过的会话页和私聊详情，保留排序、置顶、未读数和 64 位顶层位置。首次快照未提交或正在重建时，阻止离线读取。显式关闭后不再投影该范围。
  - Web 本地会话分页和两种详情入口读取调用实例的 SDK 缓存。Chrome 验证不同宿主实例隔离、未配置拒绝、关闭共享运行时后查询拒绝，以及另一实例继续读取。
  - PLAIN 私聊文本的 `noforwards` 可随 PUSH 和账号差量落库，保留原始信封的限制标记并原子推进 64 位 PTS。规范转发 RPC、其他载荷及状态应用继续跟踪。
  - SDK 解码规范 PLAIN 私聊的 `REPLY`，保留 64 位原消息位置和引用。已缓存目标按 `as_of_conv_seq` 合并，回复消息、计数与 PTS 同批提交。目标缺失时拒绝可能过时的在途历史页。
  - Web `getHistory` 暴露可选 `replyCount`。Chrome 验证 RPC 夹具回包、缓存复用及模拟断线时返回相同计数，两份 TypeScript 入口共享声明。
  - `messages.readHistory` 及收件、已发已读更新追加规范会话引用和 64 位位置。旧版请求保持原编码。规范坐标在写入接通前由网关显式拒绝，账号 PTS 不前进。规范写入及实时与差量合并继续跟踪。
  - 规范收件、已发已读和 RPC 回执的账号 PTS 沿用原 varint 标签并支持 64 位。旧入口输出原范围内的值。旧同步路径遇到超宽已读 PTS 时报告缺口。
  - SDK 按账号 PTS 合并 PLAIN 私聊的收件与已发已读回执，和消息、会话、账号游标同批提交。真实 Wire2 覆盖实时、差量和提交失败回滚。服务端规范写入与 Web 公开入口继续跟踪。
  - PLAIN 私聊 `messages.readHistory` 原子提交已读位置、剩余未读及双方账号 PTS。迁移 0119 持久化对端已发位置并回填原快照值。独立规范回执通过已协商的实时通道或差量恢复，旧连接继续处理旧坐标。
  - Rust `AccountSession::messages_read_history` 提供规范已读入口和 64 位回执，真实 PG17 验证能力协商、初始同步、位置校验、回滚和断线补齐。
  - Web `MessagingClient.markRead` 接入当前实例的规范已读，使用十进制字符串传递会话位置和账号 PTS。Chrome 验证参数、实例隔离与断线行为，两份 TypeScript 入口共享回执类型。
  - Web 本地会话查询的声明保留 BigInt 消息与已读位置，分页偏移使用可直接续查的数字。Chrome 验证超过 2^53 的会话位置和下一页查询。
  - Web 的两条 `dialog_updated` 监听路径使用同一 `positions` 字段，将顶层位置和双向已读位置以十进制字符串交付。Chrome 验证 JSON 解析保真，两份 TypeScript 声明覆盖该字段。
  - 2026-11-27 按 D13 明文阶段验收。在实际 Noise 网关和受限 PG17 同节点联测已启用宿主、未启用宿主与同宿主旧客户端。移除能力配置后由新的节点实例返回旧版状态。SDK 在线接收、断连续拉、64 位位置和写失败回滚的原生回归通过。Chrome 156 库测试 91 项、IndexedDB 合同 3 项通过，两份 TypeScript 入口核对通过。staging 和真机验收继续由第 6、8 节跟踪。
