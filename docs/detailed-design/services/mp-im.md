# mp-im 可选 IM：客服 / 通知会话（feature `im`）

> 权威级别：服务端模块设计（第 4 级）。依据：决策 D9（v1 只做客服 / 通知会话）、`ids-time-config.md` §4（feature `im` 默认关）、`api-conventions.md` §8（wire2 主版本并存 18 个月）、`api/catalog.md` §8 `open.im.messages.send`、`open.notify.send`、错误码 3800–3802、套餐 `im_tier`/`max_messages_month`。架构 §N（IM 协议存储与推送通道）、§R（搬迁处置表）、§P30 P7。本模块 **P7 启用**；P0–P6 只保证 `--features im` 能编译、迁移可条件执行。

## 1. 定位

为小程序提供"与用户的客服会话（双向单聊）"和"通知会话（平台 / 小程序 → 用户单向）"。复用 agent-code-platform 的整套 IM 协议栈（协议服务 8081、wire2、离线、推送），通过身份映射把"小程序 + 终端用户"映射为 IM 协议的 `app_id` + 用户；不做群组、频道、媒体消息、已读撤回（企业版 `im_tier=group` 再议）。

## 2. 复用清单

| 来源 | 处置 | 说明 |
|---|---|---|
| `crates/im-protocol`（`wire2/`、`codec.rs`、`message.rs`、`server/`、`transport/`、`rpc_context.rs`） | [搬] optional 依赖，仅 feature `im` 链接 | 协议服务与 wire2 编解码 |
| `crates/backend/src/messaging/{protocol_server.rs, protocol_server/, connection_manager.rs, connection_adapter.rs, message_router.rs, session.rs, offline_handler.rs, ordering_deduplication.rs, message_history.rs, update_state.rs, updates_handlers.rs, wire2_auth.rs, wire2_keyset.rs, wire2_streams.rs, auth_handlers.rs, account_handlers.rs, chat_handlers.rs, message_ops_handlers*, device_token_handlers.rs, push_bridge.rs, tenant_app_scope.rs, permission_integrator.rs, repository_manager.rs, integration.rs}` | [搬] 进 `mp-im`，`#[cfg(feature="im")]` | 单聊、离线、去重、更新流、设备 token、推送桥 |
| `messaging/{channel_*, matchmaking_*, feed_handlers.rs, e2ee_handlers.rs, legacy_secret_chat_handlers.rs, *stickers_handlers.rs, saved_gifs_handlers.rs, bot_assistant_handlers.rs, contacts_users_handlers.rs}` | 删除或 `cfg(any())` 屏蔽 | 超出 D9 范围（贴纸走 feature `animation` 另行评估） |
| `crates/backend/src/updates/`（`push/`、`event_bus/`、`backends/`） | [搬] | APNs / FCM / Harmony Push（agent-base ADR-0010） |
| `api/admin_impl/{admin_chats,admin_messages,admin_reports,admin_moderation,admin_protocol}.rs` | [搬] 收窄 | 运营审核 IM 内容 |
| `api/admin_impl/{admin_channels,admin_join_requests,admin_matchmaking,admin_feed}.rs` | 删除 | 架构 §R |
| `migrations/2026-10-27-*_ab_im_*`（含 `100002_ab_im_tenant_scope` 的 `tenant_app_id_mappings`、`ab_im.app_tenant_id()`、`derive_tenant_id()` 触发器） | [搬] 编号 0100+，`mp-migrate up --features im` 时执行 | schema `ab_im` 保留原名（避免改动海量 SQL） |
| `repository/diesel_impl/tenant_tx.rs::run_for_app` | [搬] 移入 `mp-im` | IM 事务按协议 app_id 解析租户 |
| main.rs:574-635 启动 `IntegratedMessagingService` | [参: main.rs:574-635] | 仅 `MP_ROLE` 含 `im` 时（`mp-server.md` §3 第 16 步） |

## 2a. 模块树与 feature 门控

```text
mp-im/                      # crate 整体 optional：mp-server/im 通过 mp-im/websocket 启用 server
  src/lib.rs                pub fn configure(cfg: &mut ServiceConfig, state: &ImServices)；pub async fn start(...)/stop()
  src/protocol/             [已搬: Wire2 会话装配、Noise 入站、平台鉴权、跨节点恢复、WebSocket 路由与设备生命周期、RPC 分发]
  src/routing/              [已搬: 消息模型、消息路由、排序去重、离线队列、跨端一致性、传输故障处理、存储保留评估、兼容搜索、更新状态、RPC 注册与准入]
  src/cluster/              [已搬: 节点注册、心跳、分片路由、故障转移]
  src/updates/              [已搬: 类型与契约、计算、计数缓存、内存、Redis、PostgreSQL、ScyllaDB、Basu、写入]
  src/handlers/             [搬: messaging/{auth_handlers.rs, account_handlers.rs, chat_handlers.rs, message_ops_handlers*, updates_handlers.rs, device_token_handlers.rs}]
  src/push/                 [搬: updates/push、messaging/push_bridge.rs]
  src/p2p/mailbox/          [已搬: 邮箱类型、仓储接口、配额、内存实现及清理服务]
  src/p2p/{call,peer,peer_certificate}.rs
                            [已搬: 通话、对等端发现、内存仓储和证书授权接口]
  src/p2p/rpc/              [已搬: 通话、对等端和邮箱的 Wire2 RPC 处理器]
  src/tenancy.rs            [已搬: PostgreSQL app_id 解析与租户事务]
  src/mapping.rs            [新] user_map、miniapp_bot、host_app ↔ 协议 app 分配
  src/open_api.rs           [新] /v1/open/im/messages:send、/v1/open/notify:send
  src/moderation.rs         [新] ModerationHook + 默认关键词实现
  src/admin.rs              [搬: admin_impl/{admin_chats,admin_messages,admin_reports,admin_moderation,admin_protocol}.rs] 收窄
```

`mp-server` 中所有引用写成：

```rust
#[cfg(feature = "im")] { if roles.has(Role::Im) { state.im = Some(mp_im::start(&cfg, &state).await?); } }
#[cfg(not(feature = "im"))] cfg.default_service_for("/v1/open/im", im_disabled_handler); // 统一 3800
```

`mp_im::routing::rpc_registry::MethodRegistry::new` 接收频控实现、审计接收端和宿主方法清单。宿主调用 `register_catalogued` 声明清单中的方法归属，再用 `validate_manifest_factory_coverage` 校验注册完整性。同步与异步分发使用相同的认证和频控规则。平台包装器接入生成的方法清单及 `SystemMetrics`。 [兼容网关装配示例](../../../crates/mp-server/src/messaging/gateway/method_registry.rs)

独立进程启动时校验 27 个一元业务方法的注册覆盖，并用共享分发器接入方法各自的时限和取消规则。默认按账号及方法每 60 秒允许 60 次请求，拒绝时返回 429 和 `FLOOD_WAIT_*`。双副本可用 `RATE_LIMIT_BACKEND=redis`、相同 Redis 命名空间及相同 `RATE_LIMIT_REDIS_PREFIX` 共享窗口。Redis 后端不可用时回退到本机窗口。 [独立网关装配示例](../../../crates/mp-im/src/bin/mp-im-gateway/rpc_policy.rs)

`mp-im::routing::dialog_state` 提供兼容会话快照 `DialogData`、消息事件更新、已读水位判断及列表分页。宿主先在应用和账号范围内读取会话，调用共享规则后持久化结果。PostgreSQL、ScyllaDB 和内存仓储沿用置顶优先、最近活动优先及同序键稳定排序。旧数据省略 `owner_user_id` 时可直接读取。两个原宿主模块继续导出相同类型和函数。 [独立调用示例](../../../crates/mp-im/tests/dialog_state_contract.rs)

开启 `mp-im/server` 可直接构造 `routing::cross_platform_consistency::CrossPlatformConsistencyManager`，管理实例内设备登记、切换和待同步消息。`routing::transport_failure_handling::TransportFailureHandlingManager` 提供兼容故障分类、重试策略、候选传输和待处理消息队列，其健康检查沿用内置模拟。两个模块共用 `routing::models::Message`，兼容宿主从原路径导出共享类型。 [跨端一致性示例](../../../crates/mp-im/src/routing/cross_platform_consistency.rs) [故障处理示例](../../../crates/mp-im/src/routing/transport_failure_handling.rs)

`routing::storage_management::StorageManager` 接收消息页读取器和完整性校验器，共享候选筛选、保留策略、容量估算和统计更新。兼容宿主按原分页读取消息，将完整记录交给现有校验器并保留 `AppError` 映射。兼容结果的 `messages_deleted` 与 `storage_freed_bytes` 表示评估值。 [共享接入示例](../../../crates/mp-im/tests/storage_management_contract.rs)

`routing::secure_search` 接收已授权的 `SearchScope::new(app_id, user_id)`，由嵌入方提供消息记录、首屏读取和加密适配器。索引、联想词和重建归同一绑定。搜索及重建参数中的账号须与此绑定一致。消息范围包含本应用由当前账号发送的记录及其收到的私聊。重建成功后一次替换全量索引。兼容宿主保留现有构造调用、结果结构、仓储分页及 `AppError`。 [独立接入示例](../../../crates/mp-im/tests/secure_search_contract.rs) [宿主接线](../../../crates/mp-server/src/messaging/secure_search.rs)

`mp_im::routing::performance` 提供进程内连接池、滚动延迟统计和兼容模拟投递。集成方可直接对采样的真实耗时调用 `PerformanceMonitor::record_delivery`。兼容优化器启动可选的周期统计，并在最后一个所有者释放时结束任务。原 `ProtocolServer::deliver_message_optimized` 使用模拟回执，实际消息沿 Wire2 投递链路运行。 [共享调用示例](../../../crates/mp-im/src/routing/performance.rs) [协议性能基线](../../../perf/baseline/im.json)

例如，记录一次耗时 42 毫秒的成功投递后，可从同一实例读取统计。

```rust
use mp_im::routing::performance::PerformanceMonitor;
use std::time::Duration;

let monitor = PerformanceMonitor::new();
monitor.record_delivery(Duration::from_millis(42), true).await;
assert_eq!(monitor.get_metrics().await.successful_deliveries, 1);
```

兼容 `messages.readHistory` 调用 `mp-im::routing::read_history::read_legacy_history`。嵌入方传入连接上下文，并实现 `LegacyReadHistoryHost`，提供默认应用、成员核验、快照读写和 Updates 发布。共享库从连接确定存储应用和账号，私聊按账号归属读取会话，群聊先查成员。重复或较旧的位置返回 `pts_count=0`，无需分配 PTS 或再次发布。旧路径保留回执位置范围，信封 v2 路径使用完整 64 位 PTS。 [调用示例](../../../crates/mp-im/src/routing/read_history/tests.rs)

仍注册的 `messages.readMessageContents` 使用 `mp-im::routing::read_history::contents::read_message_contents`。共享层校验消息 ID，并按同一个连接应用、账号和设备分配 PTS、标记内容已读及发布更新。宿主适配内容元数据仓储和 Updates 队列。 [调用示例](../../../crates/mp-im/src/routing/read_history/contents/tests.rs)

`messages.getMessages` 使用 `mp-im::routing::history::lookup::lookup_messages(&host, context, params)` 校验应用、限制批量大小、去重及按请求顺序编码。`MessageLookupHost` 提供原生记录、群与频道成员范围及协议转换。共享层按账号、私聊收件方、群和频道的顺序读取近期记录，再用协议 ID 索引补查缺失项。两次读取都用 `MessageLookupScope::can_read` 复核记录及目标应用，并按请求复用同一次群和频道成员查询。PostgreSQL 先按连接应用读取最近账号窗口，兼容元数据中的旧 ID。 [调用示例](../../../crates/mp-im/src/routing/history/lookup/tests.rs) [旧 ID 回归](../../bugfix/BugFix-20261202-im-legacy-account-message-lookup.md)

兼容宿主把八个消息查询处理器按名称填入 `mp_im::protocol::message_queries::MessageQueryHandlers`，使用 `entries()` 的次序注册。共享清单提供固定方法 ID、认证和写操作标记，宿主保留仓储构造、目录属主及信封 v2 读取覆盖接线。 [目录示例](../../../crates/mp-im/src/protocol/message_queries.rs)

回复、讨论、未读提及、近期位置和浏览计数共用 `mp-im::routing::history::legacy_queries::read_legacy_history_query`。共享入口检查连接租户与应用绑定，解码后解析对端并选择仓储。`LegacyHistoryQueryHost` 提供私聊原生读取、兼容近期窗口、授权群频道读取和消息投影。原生回复页与讨论页直接投影，兼容窗口按旧规则选出结果。 [调用示例](../../../crates/mp-im/tests/legacy_history_queries_contract.rs)

兼容 `messages.getReplies` 通过 `mp-im::routing::history::replies::LegacyRepliesQuery` 校验父消息、对端和页大小，并用共享函数编码回执。宿主校验应用及成员身份。PostgreSQL 用连接租户、应用和私聊双方筛选可见回复，再应用消息 ID 上下界、偏移及页大小。匹配到缺少原生协议 ID 的旧记录时使用近期兼容读取，由历史元数据或存储 UUID 还原 ID。群、频道及其他后端也在近期读取范围内执行选择规则。 [调用示例](../../../crates/mp-server/src/messaging/message_ops_handlers/history.rs) [本地合同](../../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs)

兼容 `messages.getDiscussionMessage` 通过 `mp-im::routing::history::discussion::LegacyDiscussionQuery` 校验父消息和对端，选择父消息与直接回复，并生成旧版回执。宿主提供已授权的对端、消息仓储和协议消息投影。原生 PostgreSQL 在选择完当前私聊的父消息和回复后返回最多 100 条。含未索引消息的私聊继续通过近期兼容读取还原历史 ID。回执位置和未读数量由当页消息计算。 [调用示例](../../../crates/mp-server/src/messaging/message_ops_handlers/history.rs) [本地合同](../../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs)

兼容 `messages.getUnreadMentions` 和 `messages.getRecentLocations` 通过 `mp-im::routing::history::recent::LegacyRecentQuery` 校验参数、分类消息、分页和编码。PostgreSQL 在截取近期记录前按租户、应用及私聊双方筛选，也读取尚未索引的历史 ID。兼容仓储归并双方的有界近期记录。未读提及只选入站且当前账号未读的消息，再应用协议 ID 边界和偏移。近期位置可以包含两个方向。 [调用示例](../../../crates/mp-server/src/messaging/message_ops_handlers/history.rs) [本地合同](../../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs)

兼容 `messages.getMessagesViews` 通过 `mp-im::routing::history::views::LegacyViewsQuery` 读取浏览、转发和回复计数。宿主提供授权会话的近期记录。私聊在 PostgreSQL 截取最多 1,200 条近期候选前核对租户、应用和双方账号。共享层按请求顺序回执，保留重复 ID，未命中返回零值。`increment` 继续返回 501。 [调用示例](../../../crates/mp-server/src/messaging/message_ops_handlers/queries.rs) [本地合同](../../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs)

兼容 `messages.getChats` 调用 `mp-im::routing::chat_details::read_chat_batch`。宿主按连接应用及账号提供可见群列表。共享入口接受最多 200 个群号，保留请求顺序，每个可见群只返回一次。已删除、不可见和非正群号不会进入结果。 [调用示例](../../../crates/mp-im/tests/legacy_chat_reads_contract.rs)

兼容 `messages.getFullChat` 调用同模块的 `read_full_chat`。共享入口复用历史查询的连接范围解析，核对绑定和成员资格后才读取群资料与成员列表。宿主通过 `FullChatReadHost` 接入仓储并复用共享分页归并。PostgreSQL 在映射租户事务中读取，回包保留群角色、邀请人和加入时间。 [宿主适配示例](../../../crates/mp-server/src/messaging/message_ops_handlers/queries.rs) [本地合同](../../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs)

独立 Wire2 网关将 `messages.deleteChatUser` 登记为认证写方法，复用群写入的同步基线、配额和提交后状态发布。持久操作 UUID 支持取回原移除结果，名册、成员区间、状态删除标记和稳定回执由 PostgreSQL 在同一事务提交。同位置重新入群保留两段成员历史。 [请求和回执示例](../../../web/apps/im/docs/group-storage-api.md#独立网关移除-api) [实库装配合同](../../../crates/mp-im/tests/group_creation_postgres_contract/rpc.rs)

兼容群文本、媒体与相册发送以及批量撤回共用应用范围内的成员读取。授权、分页和 Updates 都沿用该次消息操作的生效应用。群发送排除调用方的接收者重复项，撤回使用授权后的名单投递实际删除的消息 ID。 [发送接入](../../../crates/mp-server/src/messaging/message_ops_handlers/send.rs) [撤回接入](../../../crates/mp-server/src/messaging/message_ops_handlers/message_mutations.rs)

兼容 `messages.deleteMessages` 由 `mp_im::routing::message_deletion::rpc::delete_messages(&host, context, params, now)` 执行。嵌入方通过 `DeleteMessagesHost` 提供应用内记录、当前群成员、会话快照、删除回执和 Updates。共享处理器先授权全部选中记录，再删除存储 UUID，按实际删除的记录选择账号和会话更新。例如两条私聊分别撤回给两个对端，各对端的补差只包含自己会话的一条。调用者的回执以本账号实际收到的消息 ID 数为 PTS 步长，跨账号事件不携带调用设备。 [独立调用示例](../../../crates/mp-im/src/routing/message_deletion/rpc/tests.rs) [宿主接入](../../../crates/mp-server/src/messaging/message_ops_handlers/message_mutations.rs)

`mp_im::protocol::message_mutations::message_mutation_entries` 通过注入删除与置顶处理器组装四个兼容消息变更入口。置顶入口校验请求后调用宿主审计回调，并编码空 Updates 回执。当前置顶仅记录审计，旧版编辑和反应写入继续在解码前返回 501。 `mp_im::protocol::emoji_reactions` 提供表情、反应目录、对端设置和草稿的十一条注册记录，沿用对应参数校验及状态未实现时的响应。 [消息变更合同](../../../crates/mp-im/src/protocol/message_mutations/tests.rs) [表情和反应合同](../../../crates/mp-im/src/protocol/emoji_reactions/tests.rs)

`mp_im::protocol::contacts` 提供七条兼容联系人入口。宿主通过 `ContactStore` 接入原有仓储。调用 `handle_contacts(&store, operation, context, params, clock)` 时，连接账号用于列表、导入、删除与拉黑操作，连接应用用于对端解析和黑名单回包。导入分出重试项，删除过滤自身和无效 ID，拉黑与解除拉黑共用目标校验。提供联系人列表与黑名单分页，`contacts.getStatuses` 保留校验后的 501 响应。 [独立调用示例](../../../crates/mp-im/src/protocol/contacts/tests.rs) [宿主接线](../../../crates/mp-server/src/messaging/message_ops_handlers/contacts.rs)

`mp_im::protocol::privacy` 提供 `get_privacy` 和 `set_privacy`。兼容宿主通过 `PrivacyStore` 接入原隐私仓储。共享层按连接账号与隐私键访问仓储，完整校验规则后才替换，并以仓储回读结果生成协议响应。 [独立调用示例](../../../crates/mp-im/src/protocol/privacy/tests.rs) [宿主接线](../../../crates/mp-server/src/messaging/message_ops_handlers/account.rs)

兼容文本和截图通知使用 `mp-im::routing::send::single` 编排消息计划、提交后投递、会话更新和回执。`SingleSendHost` 提供群成员授权、原生存储、投递、快照与审计。文本保留认证、路由和持久化追踪。截图服务消息包含原回复引用、截图动作和客户端幂等键。首次提交后处理待发布的更新，然后推进快照。重试使用原消息 ID 和时间，回包 SEQ 为零。 [独立用例](../../../crates/mp-im/tests/legacy_single_send_contract.rs) [宿主接线](../../../crates/mp-server/src/messaging/message_ops_handlers/send.rs)

兼容媒体、相册和转发共用 `mp-im::routing::send::batch::execute_batch_send`。宿主实现 `BatchSendHost`，提供群成员授权、批次提交、提交后投递、会话和审计接口。共享入口按请求顺序生成消息与幂等键，依据提交结果调用投递和会话接口并生成回包。频道回执的 SEQ 为零，重试取批次末条的原 PTS。账号媒体回执使用 `UpdatePtsChanged`。 [调用示例](../../../crates/mp-im/tests/legacy_batch_send_contract.rs) [实库合同](../../../crates/mp-server/tests/im_send_media_channel_postgres_test.rs)

`mp-im::routing::send::store` 定义以宿主消息类型参数化的发送计划和存储契约。消息与计数器分开写入时，共享执行器先分配消息位置，再依请求顺序写入消息，随后记录发送方与接收方更新。仓储按原客户端键识别重试。两条路径共用接收方排序及已写入更新的投影。 [独立调用示例](../../../crates/mp-im/tests/legacy_send_store_contract.rs)

事务后端通过 `SendTransaction` 提供同一连接上的查重、计数、消息和 Updates 写入。共享执行器先查整批客户端键，再按账号升序分配 PTS 和 SEQ。写入顺序保证消息、幂等记录、outbox 和需要持久化的 Updates 一起提交，回包将发送方更新放在最前。并发重试导致回滚后，可重新开启一次租户事务。宿主负责 PostgreSQL 连接、租户绑定、原生消息和 SQL 操作。 [独立事务示例](../../../crates/mp-im/tests/legacy_send_transaction_contract.rs) [实库事务合同](../../../crates/mp-server/tests/im_send_atomic_postgres_test.rs)

兼容转发在构造写入计划前按消息所属应用核对调用方在来源群和目标群的成员资格。同群只核对一次，授权失败返回 403。转发到群继续保存来源引用，并为发送方写入账号更新。 [群转发回归](../../bugfix/BugFix-20261202-im-group-forward-app-scope.md)

`mp_im::routing::dialog_unread` 执行 `messages.markDialogUnread` 和 `messages.getDialogUnreadMarks`。宿主用 `DialogUnreadMarkHost` 提供默认应用、对端授权和按应用账号分区的仓储。父对端先于存储读取授权，列表过滤已不可见的会话。调用 `mark_dialog_unread(&host, context, params, publish)` 时，标记写入成功后才交给 `publish` 发布账号 Updates。例如两台设备分别标记私聊和文件夹，读取时可同时看到两条结果。默认应用继续读取原隐私规则保存的标记，当前值和清除记录优先。 [独立调用示例](../../../crates/mp-im/src/routing/dialog_unread/tests.rs) [实库用例](../../bugfix/BugFix-20261202-im-dialog-unread-app-scope.md)

`mp_im::protocol::read_state::MessageReadStateHandlers` 按兼容次序生成讨论、已读、群资料和输入状态的八条注册记录。宿主传入依赖仓储的六个处理器。共享目录自带 `messages.receivedMessages` 的无状态回执，以及 `messages.readMentions` 校验后返回 501 的现有行为。`handle_read_discussion` 在解码前验证租户与应用，再解析讨论对端并调用宿主的成员检查，通过后返回原有 501。 [接口合同](../../../crates/mp-im/src/protocol/read_state/tests.rs) [宿主讨论接线](../../../crates/mp-server/src/messaging/message_ops_handlers/read_state.rs)

`mp_im::protocol::dialog_methods` 提供五条会话筛选和三条收藏会话置顶记录。兼容宿主用 `entries.extend(dialog_methods::filter_entries())` 和 `entries.extend(dialog_methods::saved_pin_entries())` 在原位置注册。共享处理器保留解码、身份及选择器校验，缺少对应状态实现时返回原有 501。 [注册示例](../../../crates/mp-server/src/messaging/message_ops_handlers/registration.rs) [会话合同](../../../crates/mp-im/src/protocol/dialog_methods/tests.rs)

`routing::dialog_state::pinned` 提供兼容置顶会话的范围校验和回执。例如私聊快照指向消息 31 时，宿主从双方会话中匹配 31。近期页没有这个位置时，宿主按应用查索引，再核对双方。群与频道的资料读取使用当前应用的成员资格或频道创建者资格。 [置顶实库用例](../../bugfix/BugFix-20261202-im-pinned-dialog-scope.md)

兼容置顶写入也使用同一模块的对端解析、去重及更新。例如调用方重排频道和群，宿主先在同一个应用校验两项权限，再提交完整顺序。任何显式对端失权时请求整体拒绝。非强制合并只追加仍有访问权的旧对端。 [写入与事务回归](../../bugfix/BugFix-20261202-im-pin-write-scope.md)

`routing::dialog_state::folders` 解析并验证兼容批量文件夹请求，复用置顶的群频道访问检查。例如同一会话先移到文件夹 2 再移到 3，仓储只写入最终值 3，回执按请求顺序报告两项。任一项格式或授权失败时批次在写入前返回，PostgreSQL 写入失败时整批回滚。 [文件夹合同](../../bugfix/BugFix-20261202-im-folder-batch-scope.md)

`routing::dialog_state::list` 共享兼容 `messages.getDialogs` 的排序、游标边界和回包规则。例如首屏与偏移页都从当前应用内可见的群、频道及私聊快照计算总数，只有当页行加载消息。PostgreSQL 群成员列表使用应用映射的租户事务。 [列表实库用例](../../bugfix/BugFix-20261202-im-dialog-list-scope.md)

`routing::dialog_state::peer_dialogs` 提供 `messages.getPeerDialogs` 的兼容选择器和回包。例如账号 42 读取与 77 的指定会话，旧连接及 Wire2 的 `result` 均从当前应用的双方记录选取最近消息。重复选择器只返回一条会话，查不到消息时顶部位置为 0。 [请求和实库示例](../../bugfix/BugFix-20261202-im-peer-dialog-head-scope.md)

`routing::dialog_state::saved` 校验 `messages.getSavedDialogs` 和 `messages.getSavedDialogsById` 的选择器，并提供分页和回包。例如指定父频道 771 时，结果只含授权的频道 771。列表可从群 771 之后继续读取较早的同号频道。旧数字偏移和缓存哈希继续受支持。 [分页与实库示例](../../bugfix/BugFix-20261202-im-saved-dialog-scope.md)

兼容截图通知调用 `routing::send::screenshot::LegacyScreenshotSend`。`decode` 接收已认证账号和连接应用，校验私聊目标、回复 ID 与 `random_id`。`build_update` 生成 `MessageActionScreenshotTaken`，将发送方更新标记为出站。`receipt` 返回宿主提交的发送方更新，重复请求沿用原消息 ID 与零 SEQ。 [调用示例](../../../crates/mp-server/src/messaging/message_ops_handlers/send.rs) [PostgreSQL 合同](../../../crates/mp-server/tests/im_send_media_channel_postgres_test.rs)

频道已读的兼容 Rust 处理器调用 `mp-im::routing::read_history::channel::read_channel_history`。共享层按连接应用和频道分配 PTS，重复确认沿用原水位。当前 Wire2 网关按 D10 将 `channels.readHistory` 和 `channels.readMessageContents` 标记为退役。仍注册的 `updates.getChannelDifference` 使用共享频道选择器。 [调用示例](../../../crates/mp-im/src/routing/read_history/channel/tests.rs)

P0 搬迁第一刀：原 `crates/backend` 中 IM 代码只加 `#[cfg(feature = "im")]`，不删除（架构 §R），P7 前再移动到 `mp-im` crate。

集群实现由 `mp-im/server` 导出，Redis 适配由 `mp-im/redis-cache` 启用。启用了 IM 与 Redis 的服务启动时通过 `ClusterRuntime::start_configured` 传入平台键前缀解析器。环境变量 `CLUSTER_REDIS_PREFIX` 保持物理前缀覆盖优先级。注册表复用 `mp-infra` 的 Redis 连接与键映射。

`mp-im/postgres` 通过 `ab_im.app_tenant_id` 解析协议应用，绑定 `ab.tenant_id` 后执行仓储操作。服务端保留 `TenantTx::run_for_app` 的入口与错误类型。邮箱的 PostgreSQL 仓储和后台清理适配器仍位于 `mp-server`，复用独立 crate 提供的仓储契约与配额规则。

`mp-im::protocol::platform_auth::PlatformSessionAuthenticator` 验证平台签发的 IM JWT、Noise 设备绑定和宿主应用范围，并通过租户事务检查 PostgreSQL 会话、续期凭据、在线撤销及推送设备。Auth 签发方复用该模块的 JWT 声明结构。宿主提供签名密钥、受限数据库连接池和时钟。

`mp-im/websocket` 提供 HTTP 升级、出站帧队列、共享 `Wire2WebSocket` actor 和 `SocketCleanup`。actor 串行接收入站二进制帧，维护心跳、出站顺序与关闭原因，并把断连处理移交给网关运行时。兼容宿主的 `/ws/integrated` 通过 `Wire2WebSocketHost` 注入协议处理、在线事件和指标。

两个入口的 `Wire2WebSocketHost::input` 调用 `Wire2WebSocketLink::receive`。宿主用 `Wire2SocketRuntime` 提供消息服务、凭据与恢复验证器以及退役方法清单。共享接线在同一连接锁内处理 Noise、临时设备登记、已验证身份绑定和 RPC 分发。兼容宿主通过 `protocol_user_id` 应用原账号映射，并在 `authenticated` 中登记在线目录及发布设备事件。该回调在协议推送目标绑定成功后执行。关闭连接时，两种入口调用 `Wire2WebSocketLink::detach` 注销并保存恢复快照。 [独立网关接线](../../../crates/mp-im/src/protocol/websocket/gateway.rs) [兼容宿主接线](../../../crates/mp-server/src/messaging/connection_adapter.rs)

`Wire2WebSocketGateway` 接收已注册业务处理器的 `MessageServer`、`Wire2SessionAuth`、网关运行时句柄及传输设置。Actix 应用以 `web::Data` 提供实例，并调用 `Wire2WebSocketGateway::<S>::configure` 挂载 `/ws/integrated` 和 `GET /v2/wire/keyset`。HTTP 监听停止后调用 `drain`，等待断连注销和恢复快照完成。`cargo test -p mp-im --features websocket --lib protocol::websocket::gateway::tests` 在真实回环监听器上验证签名密钥发现、加密 RPC 和断连清理。

启用 `websocket,postgres` 后，`with_postgres_envelope(pool, config, check_quota, publish)` 在独立网关注册发送、收件箱读取与确认、首次同步、差量、会话列表、指定会话查询、私聊和群历史、私聊已读及稳定群创建。连接认证后登记授权活动，首次同步响应入队后释放对应的 `DeviceReady` 作业。发布回调接收已提交的 PTS 或账户状态；群创建的 `UpdateState` 只使用内嵌 `StateEntry.seq`，不推进消息位置。投递端调用既有 `deliver_committed_pts`，按当前宿主和账号选择连接，并沿用设备级投递 ID。稳定群请求、取消与重放合同见 [群存储 API](../../../web/apps/im/docs/group-storage-api.md)。独立进程需要提供发布与消费通道。

独立和兼容网关通过 `mp-im::envelope::activity` 每小时维护一次在线 v2 授权。节点仅刷新本机已完成同步且可推送的连接，按授权去重，活动时间超过一天时才写入。每批最多 500 个授权。任务随后清理已过期的 Wire2 恢复快照。自定义独立宿主可在启动时调用 `start_online_envelope_activity().await` 并在关闭时等待返回的任务句柄。

再启用 `redis-cache` 可使用 `with_redis_envelope(pool, config, check_quota, cache, node_id)`。调用方提供部署的 `CacheClient` 和集群节点 ID，并持有返回的 `RedisEnvelopeRelay` 直到关闭。网关把已提交的私聊 PTS 或账户状态交给本机投递，并通过独立队列发布到 `mp:im:cluster:push`。状态使用既有 Realtime 通知外形，外层 PTS/QTS/SEQ 为零，状态位置保留在实体条目中；接收端校验广播作用域和 IM 0101 的状态结构约束。兼容网关和独立网关共用 Redis 事件格式，订阅端忽略本节点回环。同一订阅在 Redis 恢复后自动接回。客户端按 PostgreSQL 中持久化的 PTS/账户 SEQ 补齐停机期间遗漏的更新。发送格式单元合同与真实 Redis/多节点验收必须分别记录。

Redis 通道同时承载设备在线查询。兼容与独立网关复用 `mp-im::push::device_presence`，两者都按应用与账号读取本机可接收更新的连接。发起节点用共享注册表确定应答节点，并在一秒内收齐回复。注册表读取失败或缺少回复时返回错误，调用方可以推迟设备外推。旧发布连接失败时，在线查询和回包可在新连接重发一次，按查询 ID 和节点去重。

```rust
let presence = relay.device_presence();
let online = presence.online_devices(&cluster.registry, app_id, user_id).await?;
```

`mp-im/external-push` 提供 APNs、FCM、Harmony、密文端点解析和宿主凭据选择。独立网关在 Redis 默认模式下，从已提交的私聊 PTS 事件发起离线派发。派发器重新读取未读状态及端点，确认目标设备离线且平台授权仍有效，再按宿主凭据选择供应商。消息正文继续留在 IM 存储。供应商收到通用通知和会话引用。

独立宿主使用 `PlainDmPushDispatcher::run_until_shutdown(receiver, shutdown)` 运行首次外推。收到停机通知后关闭输入队列，继续处理已接受的事件，并等待供应商结果写回。Redis 在线查询和集群登记在等待期间保持可用。独立网关沿用后台任务的停机上限。 [独立宿主接入示例](../../../crates/mp-im/src/bin/mp-im-gateway.rs)

兼容 Updates 消费者通过 `ExternalPushWork::for_notification` 应用首推策略。共享代码从同一通知取得旧版载荷和去重键，或根据收件人 PTS 从 PostgreSQL 重新读取 v2 私聊的未读状态、设备范围和 `session_ref`。消费者把在线投递结果及供应商交给 `ExternalPushWork::deliver`。宿主实现 `DispatchTargets`，提供版本化端点解析及失效清理。共享派发器在查询在线状态前复核解析结果的租户、应用、账号和设备。 [兼容调用示例](../../../crates/mp-server/src/updates/event_bus/consumer.rs)

兼容重试使用 `mp_im::push::retry::ExternalPushRetryWorker`。构建时传入同一地址解析器、供应商、失败仓储和退避配置。宿主可通过 `with_push_delivery` 提供在线设备查询，通过 `new_with_metrics` 提供指标。重试匹配原设备和供应商，并在任务已绑定端点版本时复核该版本。 [宿主装配示例](../../../crates/mp-server/src/updates/push/external_push_runtime.rs)

宿主用 `spawn_managed` 启动重试并保留共享任务句柄。关闭时调用 `request_stop`，重试在每次领取前检查信号。宿主调用 `shutdown` 等在途任务写回并退出，再关闭 Redis 投递。取消等待后再次调用 `shutdown` 可以继续等待。 [停机回归](../../bugfix/BugFix-20261130-im-push-retry-shutdown.md)

首次供应商调用出现暂时故障时，派发器通过原有 PostgreSQL 失败仓储保存重试意图。重试锚定原始 PTS、设备和端点版本。网关的实时转发与外推使用不同队列。独立进程的定时重试消费继续由 F5 跟踪。

使用平台凭据的嵌入方调用 `start_platform_revocations(authority, Some(cache))`，退出时等待返回句柄的 `shutdown().await`，然后回收连接。启用 `postgres` 即可运行每 30 秒一次的授权复查。启用 `redis-cache` 时可传入与 OAuth 撤销 worker 同命名空间的缓存，收到通知即触发一轮 PostgreSQL 复查。两种入口的明确停机信号同时停止 Redis 监听和新的授权批次，正在处理的批次结束后任务退出。取消等待后可继续等待同一任务。确认失效的连接先收到加密的 `SESSION(REVOKED)`，随后收到 WebSocket 1008 关闭帧。 [接入示例](../../../crates/mp-im/tests/platform_revocation_shutdown_contract.rs)

### 独立可执行入口

独立网关和平台兼容入口使用 `mp_im::start` 和 `mp_im::stop` 管理 IM 生命周期。宿主可传入建群函数和启动 future。注册集群节点后执行启动 future，并把集群句柄交给路由与任务装配。启动失败时等待节点注销并返回原始错误。启动取消时安排注销。单节点宿主可以省略集群。

`mp_im::stop` 先等待宿主停止服务，再注销当前节点。停止服务返回错误时仍执行注销。集群注册与注销使用阻塞执行池，并发或重复停止只会注销一次。宿主继续掌握 HTTP 接受连接、后台任务和套接字清理的顺序。独立入口在 HTTP 结束后停止后台任务并收尾套接字。兼容入口先停止协议服务和集群，再让 HTTP 工作者退出并等待断连快照。 [独立入口示例](../../../crates/mp-im/src/bin/mp-im-gateway.rs) [平台入口示例](../../../crates/mp-server/src/im_bootstrap/runtime.rs)

`mp_im::PeriodicTask::spawn` 接收周期和异步批次回调。每次执行等上一批结束后才开始。拥有者先用 `request_stop` 停止取新批次，再用 `shutdown` 等待当前批次。在兼容入口中，连接监控与 Updates 消费随每轮协议启停创建和回收。退出时先等 Updates 批次完成，再关闭 Redis 投递。 [平台装配示例](../../../crates/mp-server/src/messaging/protocol_server.rs)

兼容宿主使用 `CleanupCoordinator::spawn_managed` 和 `DeadLetterReplayWorker::spawn_managed` 持有维护任务。两者在阻塞池执行同步仓储操作，并在领取新任务前检查停机信号。停机等待当前清理或重放写回，然后关闭 Redis 投递。 [启动与停机示例](../../../crates/mp-server/src/messaging/protocol_server.rs)

会话撤销、授权策略事件、授权自然过期、ScyllaDB 策略修复和审核 outbox 由 `mp_im::BackgroundWorkers` 按名称持有。宿主用 `spawn(name, future)` 登记每个工作循环，发送原停机信号后调用 `drain().await`，再关闭 Redis 投递和清理连接。若第一个停机调用在等待已领取的授权过期批次时被取消，下一次调用继续等待原句柄。完成写回后同名任务可在新一轮启动时登记。 [宿主接入](../../../crates/mp-server/src/messaging/protocol_server/dispatchers.rs)

P2P 通话过期清理和对等端吊销投递复用同一个运行态。注册 RPC 时保存后端适配，每次启动重新建立停机订阅。已排队的停机信号优先于 app 范围读取和下一批清理，已开始的批次完成后才退出。 [P2P 宿主接入](../../../crates/mp-server/src/messaging/protocol_server/p2p_runtime.rs) [清理循环示例](../../../crates/mp-im/tests/p2p_cleanup_shutdown_contract.rs)

```sh
cargo build --locked --release -p mp-im --features gateway-bin --bin mp-im-gateway
docker build -f deploy/staging/im/Dockerfile -t mp-im-gateway:local .
```

用 `python3 scripts/package/export-im-host.py <新目录>` 导出可搬移的 IM 源码包。包内包含相同的网关 Dockerfile 和构建上下文规则，可在导出目录执行上面的镜像命令。README 提供数据库角色、密钥挂载和就绪探针的用法。Dockerfile 使用构建镜像内固定版本的 Rust 编译。

独立镜像工作流在 Linux 构建 `linux/amd64` 镜像。它以镜像默认的 UID 10001 启动网关，将测试用签名密钥、Wire2 密钥集和 TLS 文件只读挂载。独立 Auth 和两台镜像网关通过真实 PostgreSQL 17 与 Redis 验证就绪、跨节点实时送达、节点退出和五条 PTS 补齐，并验证 P2P 证书吊销。验收通过后打包同一镜像的 Docker 归档、归档 SHA-256、镜像 ID 和测试回执。 [镜像工作流](../../../.github/workflows/im-gateway-image.yml)

`mp-im-gateway` 从 `IM_JWT_KEY_FILE` 读取由密钥提供方挂载的 32 字节 IM JWT 签名密钥，与平台 Auth 使用同一份密钥。Auth 继续通过 `JWT_SECRET_IM` 和 KMS 信封取得密钥。网关从 `MP_WIRE2_SERVER_STATIC_KEYS` 加载 Noise 密钥，用 `MP_WIRE2_SIGNED_KEYSET` 指向离线签名的密钥文档，并使用 `MP_WIRE2_ENVELOPE_V2_HOSTS` 指定宿主范围。宿主映射须与 PostgreSQL 一致。

独立网关与控制台可使用 Vault Transit 读写宿主推送凭据。控制台经 `KmsEnvelope::wrap` 加密，网关按当前宿主、供应商和凭据版本读取密文，再用相同包装引用解封。例如 `KMS_PUSH_CREDENTIAL_WRAP_REF=vault:im-push` 对应已建好的 Transit 加密密钥。网关仅需解密权限。 [部署配置](../ops/deployment.md#vault-transit)

用 `DATABASE_URL` 以 `ab_im_app` 连接已迁移数据库。P2P 吊销扫描和本地端点 outbox 派发需要登录能在事务内切换到 `ab_im_worker`。网关验证当前角色、迁移和 IM 表搜索路径后启动监听。`REDIS_URL` 和 `REDIS_KEY_PREFIX` 指定共享 Redis。每台网关使用各自的 `UPDATES_CLUSTER_NODE_ID`，也可从 `MP_IM_POD_UID` 派生。`SERVER_HOST` 与 `SERVER_PORT` 默认 `127.0.0.1` 和 `8081`。设置 `APP_TLS_ENABLED=true`、`TLS_CERT_PATH` 和 `TLS_KEY_PATH` 可在进程内终止 WSS。部署在 TLS Ingress 后时，进程使用内部 HTTP。

健康入口沿用 `/api/v1/health/live` 与 `/api/v1/health/ready`。就绪检查使用当前 PostgreSQL 连接验证 `ab_im_app`、PTS 表的解析路径、消息读写和计数器更新权限，以及登录切换到 `ab_im_worker` 的权限。任一项缺失时返回 503。恢复授权后，后续检查可重新返回 200。Redis 订阅不可用时标为 `degraded`。 [权限恢复合同](../../../crates/mp-server/tests/im_platform_device_id_postgres_test/standalone_delivery/readiness.rs)

独立网关收到 SIGTERM 后进入 5 秒排空窗口。就绪探针和新 WebSocket 升级立即返回 503。已建立的连接仍可处理帧。窗口结束后，HTTP 服务有 1 秒收尾时间。网关随后等待断连快照和已领取任务写回，最后注销 Redis 节点。 [停机合同](../../../crates/mp-server/tests/im_platform_device_id_postgres_test/standalone_delivery/readiness.rs)

预发部署清单将签名密钥和 Wire2 已签名密钥集分别以文件挂载，用 Pod UID 生成节点号，沿用 8081 就绪探针和 WSS 入口。 [独立网关部署](../ops/deployment.md#独立-im-网关)

在测试 PostgreSQL 和 `MP_TEST_REDIS_URL` 已配置时，可让平台凭据合同启动两个独立 WSS 进程。

```sh
MP_TEST_STANDALONE_GATEWAY_BIN="$PWD/target/release/mp-im-gateway" \
  cargo test --locked -p mp-server --features im,redis-cache,mq-nats \
  --test im_platform_device_id_postgres_test should_issue_im_credentials_when_device_session_bound
```

在同一测试环境运行三进程合同。它启动独立 Auth 和两台 WSS 网关，通过 OAuth 为两个账号换取凭据，验证跨节点在线送达。接收节点退出后，客户端换节点恢复并用 PostgreSQL 中的 PTS 补齐五条消息。随后分别验证真实 Redis 撤销通知和 PostgreSQL 定时复查触发的加密关闭。

```sh
MP_TEST_STANDALONE_GATEWAY_BIN="$PWD/target/release/mp-im-gateway" \
  cargo test --locked -p mp-server --features im,redis-cache,mq-nats \
  --test im_platform_device_id_postgres_test \
  should_deliver_and_catch_up_with_separate_auth_and_gateway_processes -- --ignored --nocapture
```

签名密钥集使用同一个 `MessageServer` 的 Noise 密钥管理器。运维通过 `MP_WIRE2_SIGNED_KEYSET` 提供离线签名的 JSON 或文件路径，嵌入方也可用 `with_signed_keyset` 显式指定。客户端用预置的 Ed25519 根公钥验证文档后选择当前密钥。端点返回 ETag 和 300 秒缓存期，匹配 `If-None-Match` 时返回 304。预发 Ingress 将两个路径映射到 `mp-im` Service 的 `http-wire2` 端口。

`mp-im::protocol::websocket::registry` 负责登记临时 Noise 设备、安装已验证授权和加密推送连接、恢复会话角色及推送权限。传输关闭后，调用方在连接锁内调用 `detach` 注销该连接，并在发送锁内保存恢复快照。兼容宿主另行维护平台在线事件和消息路由索引。`cargo test -p mp-im --features websocket --lib protocol::websocket::registry::tests` 覆盖设备替换和同步权限恢复。

`mp-im::protocol::connection::Wire2Connection` 持有 Noise 端点、现行身份和恢复所需的宿主应用范围。调用方按连接串行调用 `receive`，通过 `Wire2ConnectionHost` 提供密钥端点、设备登记、身份装配和 RPC 分发。协议运行时按 nonce 顺序发送握手、SESSION 和重放帧，并在在线撤销时先提交加密的 `SESSION(REVOKED)`。当前 Actix actor 将共享运行时的关闭通知转成 WebSocket 关闭帧。用 `cargo test -p mp-im --features postgres,websocket --lib protocol::connection::tests` 可验证独立 Noise 客户端握手和授权绑定。

`mp-im::protocol::rpc::Wire2RpcDispatcher` 使用 `MessageServer` 的注册表分派 Uk 请求并封装一元和流式响应。流式任务依次写入数据项与 `END_STREAM`，连接可继续处理 `CANCEL`。宿主通过 `Wire2RpcObserver` 同步在线角色和记录已入队的首次同步响应。用 `cargo test -p mp-im --features websocket --lib protocol::rpc::tests` 可验证独立 v2 流式连接的角色和响应顺序。

`mp-im/server` 提供 P2P 对等端发现、通话生命周期、信令投递和证书授权接口。宿主通过 `P2pCallRelay` 接入在线连接。PostgreSQL 适配器继续调用宿主的证书服务，并在同一事务提交通话终态和离线邮箱记录。

P2P RPC 处理器通过回调把原有方法元数据交给宿主网关注册表。宿主提供默认应用 ID 解析器与证书授权实现。平台连接的应用范围通过共享的 `routing::enforce_platform_app` 验证。

Updates 编解码、差量、状态计算和写入在 `mp-im` 内运行。独立 crate 提供内存、Redis、PostgreSQL 和 ScyllaDB 仓储，以及 Basu 事件队列。宿主的 NATS 适配器通过同一组契约接入。宿主启用 `otel` 时会转发 Updates 计算层的追踪开关。

消息总线适配器调用 `mp_im::updates::event_bus::broker::encode_broker_event` 获得 MessagePack 载荷和可选分区键。普通发布用 `publish_best_effort` 调用注入的发送操作。已有 Tokio runtime 时异步发布，其他调用方同步取得发送结果。持久 outbox 等待消息总线确认后才结算。宿主提供 NATS 连接、主题和指标。 [独立接入示例](../../../crates/mp-im/tests/updates_broker_contract.rs)

Updates 消费者调用 `AuthorizationPolicyVersions::apply` 校验授权策略事件，按租户 UUID、应用和账号保留最高版本。宿主通过 `AuthorizationPolicyCacheInvalidator` 接入缓存。若版本 7 已接受，随后收到同一租户另一种 UUID 写法的版本 3，消费者保留版本 7。 [应用内接入示例](../../../crates/mp-server/tests/authorization_policy_cluster_invalidation_contract_test.rs)

兼容宿主缓存移除策略值时保留已收到的版本。数据库结果晚于失效事件返回时，版本低于该记录的结果无法写入。再次读取到该版本或更新版本即可填充缓存。

`mp_im::updates::read::UpdatesReader` 提供兼容协议的状态、账号差量和频道差量，使用配置选中的仓储或内存状态。调用方提供已验证的范围、设备确认进度及未读回调。兼容网关调用同一接口，并记录延迟和需要重新获取快照的次数。

迁移后的 PostgreSQL 账号和设备日志通过应用绑定选择事务内租户。普通的 `ab_im_app` 连接池可以服务账号 PTS 和设备 QTS 的补差、区间和计数。指定固定租户的连接拒绝其他租户的分区。 [受限角色的宿主接入示例](../../../crates/mp-server/tests/updates_postgres_runtime_test.rs)

接入兼容 Updates 的本机在线设备回调时，从当前 `MessageServer::online_registry()` 取得连接目录，并调用 `mp_im::push::device_presence::online_update_device_ids(&registry, app_id, user_id)`。调用方传入已验证的应用和账号。结果按设备去重，只包含该应用内可接收实时更新的连接。异步本机查询和 Redis 对等节点查询复用同一设备筛选。 [宿主回调示例](../../../crates/mp-server/src/messaging/backend_callback_provider.rs)

嵌入兼容 Updates RPC 时，调用 `mp_im::updates::rpc` 的 `get_state`、`get_difference` 或 `get_channel_difference`。传入经过网关验证的 `RpcContext`、默认应用解析器及所需的读取回调。账号差量以认证连接的应用、账号和设备为范围，携带 `from_state` 时要求已协商信封 v2。旧差量保留已覆盖的 PTS，省略只适用于信封 v2 的已读更新。返回值是可直接发送的 Protobuf 响应。 [独立调用示例](../../../crates/mp-im/tests/updates_rpc_contract.rs)

频道差量可通过 `mp_im::updates::channel_rpc::ChannelDifferenceHandler::new(default_app_id, read, observe)` 注册到 RPC 服务。构造后的处理器默认拒绝频道读取，宿主用 `with_authorization` 接入成员授权。`is_channel_reader` 先读取 `ChannelReadScope` 所属应用的有效频道，再检查创建者或成员。授权成功后读取 PTS 与差量。兼容宿主接入原频道和成员仓储，受限 PostgreSQL 角色查询频道日志时复用应用租户事务。 [宿主实库示例](../../../crates/mp-server/tests/updates_postgres_runtime_test.rs)

兼容群管理的七个固定写操作通过 `mp_im::protocol::legacy_chat::mutation_handlers()` 提供。返回值按现有顺序携带方法 ID、名称、认证和写操作标记。兼容宿主把这些条目注册进原目录，已认证的请求继续收到各方法约定的 501 响应。 [独立注册示例](../../../crates/mp-im/src/protocol/legacy_chat.rs)

```rust
use mp_im::{
    routing::update_state::UpdateStateManager,
    updates::{
        backends::memory::MemoryQtsCounter,
        read::UpdatesReader,
        types::GetStateContext,
    },
};

let state = UpdateStateManager::new();
let progress = MemoryQtsCounter::default();
let reader = UpdatesReader::new(&state, None, &progress);
let snapshot = reader.get_state(
    GetStateContext { app_id: 9, user_id: 42, device_id: 7 },
    |_| 0,
);
```

`mp_im::updates::write::positions::UpdatePositionAllocator` 为兼容账号和频道分配写入位置，与 `UpdatesReader` 使用同一仓储或内存状态。传入已解析的应用 ID，例如 `UpdatePositionAllocator::new(&state, None).next_account(9, 42, 3)` 一次分配三个 PTS 位置和一个账号 SEQ。频道位置通过 `next_channel(9, 42)` 分配，每次推进一格。兼容宿主解析默认应用，并按原入口决定返回计数器错误或零位置。事务发送继续在同一 PostgreSQL 事务中分配位置并写入消息和 Updates。

同一个分配器的 `next_legacy_qts(9, 42)` 推进旧版账号 QTS。兼容内存状态仍使用设备零，并回传该账号已有的 PTS 和 SEQ。仓储后端沿用账号 QTS 计数分区，真实设备收件箱的位置由各自的设备分区维护。

`mp_im::updates::write::account::AccountPtsWriter` 处理同一范围内的兼容账号写入。嵌入方传入已验证的应用、账号和设备，以及已分配的位置。仓储直写入口 `persist` 也可在位置为零时分配新 PTS 和账号 SEQ。成功后返回存储携带的完整更新，供调用方发布。内存和零步长更新使用兼容事件路径。

例如启用异步消费的宿主先用 `AccountPtsWriter::prepare` 构造删除消息事件，再调用 `record(&message, true)`。仓储先让这一更新对补差可见，再登记事件 ID。后续发布仍用同一条事件，消费端按 ID 去重。兼容宿主继续负责指标、追踪和保留清理。

将事务返回的更新交给 `mp_im::updates::write::committed::publish_committed_update(&host, &message)`。符合频道类别的提交更新发布 `WriteChannel` 并检查频道保留。带 PTS 的账号更新发布 `PtsUpdate` 后检查账号保留，发布错误返回调用方。零 PTS 的账号通知沿用宿主的兼容写入入口。账号状态变更可用 `committed_account_state_event(app_id, user_id, entry)` 构造在线 SEQ 通知。`CommittedUpdatesHost` 提供总线、追踪和保留清理接入。

`mp_im::updates::write::channel_writer::ChannelUpdatesWriter` 接收已分配 PTS 的频道更新。宿主用 `prepare(WriteChannelResult { app_id, channel_id, device_id, pts, seq }, update)` 构造事件载荷，再用 `record(&message, async_enabled)` 写入。启用异步时，删除消息等需要立即补差的更新仍同步可见。写入和消费使用同一应用、频道与位置，随后由宿主发布 `UpdatesEvent::WriteChannel(message)`。

`mp_im::updates::write::qts_writer::DeviceQtsWriter` 提供兼容设备写入。宿主调用 `prepare(WriteQtsResult { app_id, user_id, device_id, qts, seq }, update)` 后，可用 `record(&message)` 直写，再发布 `UpdatesEvent::WriteQts(message)`。异步宿主可将落库交给消费者。需要实时投递时，`into_notification` 生成原设备通知格式。兼容消费者记录队列并推进本机 QTS，`UpdatesReader` 随后可读取该设备的更新。

`mp-im/postgres` 持有 PostgreSQL Updates 生产后端及旧适配器。推送失败记录通过应用绑定写入，重试 worker 在事务内使用 `ab_im_worker`。推送端点标识和失败状态在独立 crate 内定义，宿主沿用原有导入路径。

宿主配置 PostgreSQL 且计数跟随存储时，可向账号、设备和频道的写入器注入同一原生后端。账号分配的位置与日志同事务提交，设备和频道已有位置在各自日志提交时单调推进。两个适配器按分区应用固定写入事务的租户。 [受限角色实库示例](../../../crates/mp-server/tests/updates_postgres_runtime_test.rs)

兼容宿主使用 `mp_im::updates::write::device_seq_queue::DeviceSeqQueue` 写入、重放和读取待发批次。例如嵌入方把已验证的 `UpdatePartitionKey::Device` 和事件生产者传给 `write(key, date, updates, || Some(producer))`。连接恢复用 `replay(key, after_seq)` 恢复在线保留状态并读取未确认记录。启用 `with_postgres` 后，直接写入由原生后端在同一事务预留区间并保存整批，提交后发布通知。事件消费入口在同一事务领取去重 ID。两个 PostgreSQL 适配器以分区与应用条件读取和确认队列。 [设备批次回归](../../../crates/mp-server/tests/updates_postgres_runtime_test.rs)

兼容宿主向 `DeadLetterReplayWorker::with_postgres_device_seq` 注入同一原生后端。启用 `WriteDeviceSeqUpdate` 的重放白名单后，明确标记为原生事务失败且有源事件 ID 的记录使用相同的去重和分配事务。实库示例需要给专用本机 PostgreSQL 同时设置 `DATABASE_URL` 与 `MP_TEST_NATIVE_SEQ_REPLAY_DATABASE`，运行测试 `should_replay_failed_postgres_device_batch_with_other_pending_rows`。 [实库示例](../../../crates/mp-im/src/updates/event_bus/dead_letter_replay_worker.rs)

`mp-im/scylla-backend` 提供 ScyllaDB Updates 适配器。宿主同时启用 `im` 和 `scylla-backend` 时转发此 feature。启动工厂沿用原有连接和 keyspace 配置。`ScyllaUpdatesBackend::connect` 持有独立驱动 runtime，调用方也可通过 `new` 注入已建立的驱动会话。

`updates::backends::storage::UpdatesStorage::new(config)` 根据 `UpdatesConfig` 创建内存、PostgreSQL 或 ScyllaDB 实例，并组合同一组计数器和仓储。`build_trait_bundle` 返回共享句柄。宿主复用该入口，再装配 Basu 或 NATS 事件总线及监控。

`mp-im::updates::config_center` 提供进程内和分层配置，以及 `UpdatesRuntimeConfig` 的热更新。`redis-cache` 另提供 `RedisUpdatesConfigCenter`，跨实例共用持久配置和变更通知。调用方持有 `spawn_hot_reload_task` 返回的句柄，并在停机时取消任务。最后一个配置中心引用释放后，Redis 订阅退出。

```rust
use mp_im::updates::config_center::{
    RedisUpdatesConfigCenter, UpdatesConfigCenter, UpdatesConfigKey, UpdatesConfigValue,
};

let center = RedisUpdatesConfigCenter::new_with_prefix(redis_url, "im-a:updates-config")?;
let mut changes = center.watch();
center.set(UpdatesConfigKey::AsyncWriteEnabled, UpdatesConfigValue::Bool(true)).await?;
let change = changes.recv().await?;
```

`mp-im::updates::migration::DataMigrator` 接收源与目标的 `UpdatesTraitBundle`。宿主提供要复制的账号、设备或频道分区，工具返回分区处理和错误统计。旧平台导入路径继续导出同一实现。

```rust
use mp_im::updates::migration::{DataMigrator, MigrationConfig};
use mp_im::updates::types::UpdatePartitionKey;

let migrator = DataMigrator::new(source_bundle, destination_bundle, MigrationConfig::default());
let stats = migrator.migrate_partitions(&[UpdatePartitionKey::User { app_id, user_id }]);
```

`mp-im::updates::event_bus::dead_letter_replay_worker::DeadLetterReplayWorker` 接受宿主提供的 `DeadLetterStore`、Updates 仓储和重放配置。设备 SEQ 的重放需要通过 `new_with_runtime_parts` 传入事件生产者。宿主可用 `run_once(now)` 执行一次扫描，或持有 `spawn` 返回的关闭句柄运行周期任务。调用方可使用 `InMemoryDeadLetterStore`，或启用 `postgres` 后通过 `dead_letter_postgres::new_sql_store(pool)` 打开已迁移的 `ab_im.updates_dead_letters`。兼容入口仍通过原配置选择仓储。

原生 PostgreSQL 消费已标识的设备批次时，迁移 0136 使去重记录同时承载待发布区间。宿主持有 `device_seq_notifications::spawn_device_seq_notifications(postgres, producer)` 返回的周期任务，停机时等待 `shutdown()`。进程内 Basu 可直接发布，共享总线通过 `UpdatesEventProducer::publish_confirmed` 确认后才结算。 [补发契约](../../bugfix/BugFix-20261201-im-postgres-device-seq-notification.md)

`mp-im::updates::event_bus::batch::process_batch` 提供控制事件排序、分区内 PTS/QTS 写入顺序与重试。兼容消费者把应用事件与保存死信作为回调传入，平台继续记录队列指标。新死信 ID 采用 `dlq:<UUID>`，重放按存储的原 ID 查找历史记录。

```rust
use mp_im::updates::event_bus::batch::process_batch;

process_batch(events, max_retries, apply_event, |record| {
    if let Err(error) = dead_letters.save(record) {
        tracing::error!(%error, "failed to persist Updates dead letter");
    }
});
```

`mp-im::updates::event_bus::write_events::WriteEventApplier` 应用四类写入事件。它接受 Updates 仓储组合或旧状态、设备 SEQ 生产者和去重观测回调。设备 SEQ 在占用事件 ID 前检查生产者。仓储一旦领取事件，后续写入失败仍由批处理进入死信。

`updates::event_bus::dispatch::UpdatesEventDispatcher` 可直接作为 `process_pending_batch` 的事件处理函数。它把解码后的批次交给共享写入器、设备队列生命周期和授权策略版本校验。自有宿主实现 `UpdatesEventHost` 提供在线或离线投递及平台控制事件处理，可选的回调接收设备补投数量和队列大小。兼容宿主保留原有推送桥、追踪上下文与管理事件处理。 [独立接入示例](../../../crates/mp-im/tests/updates_event_dispatch_contract.rs)

`updates::event_bus::consumer` 提供 `consume_once` 和 `consume_once_async`。宿主传入 `UpdatesEventConsumer`、批次处理器和可选的积压指标回调。共享入口先处理批次，再结算符合条件的 broker 回执，最后采样积压。异步 broker 使用 `consume_once_async`。`spawn_updates_consumer` 按 `UpdatesConfig` 串行轮询，返回 `PeriodicTask`，宿主关闭投递桥前调用 `shutdown()` 等待当前批次结算。 [消费与停机示例](../../../crates/mp-im/src/updates/event_bus/consumer.rs)

```rust
use mp_im::updates::event_bus::write_events::{WriteEventApplier, WriteEventStorage};

let writes = WriteEventApplier::new(WriteEventStorage::Repository(&bundle), Some(&producer), &observe_claim);
writes.write_pts(&message)?;
```

`mp-im::updates::event_bus::device_lifecycle::DeviceLifecycle` 负责设备队列的上线恢复、离线 TTL 和登出清理。宿主为 `online` 提供通知投递与可选的队列观测回调。`confirm_qts` 由 RPC 与事件消费者共用，依据已确认和已删除水位为设备安排幂等清理任务。

```rust
use mp_im::updates::event_bus::device_lifecycle::confirm_qts;

let confirmed = confirm_qts(qts_counter, device_partition, qts, total_shards, now, |task| {
    cleanup_store.save_task(task)
})?;
```

`mp-im::push::delivery_bridge::ProtocolPushBridge` 接受任意 `ServerStorage` 的协议服务。调用方提供默认应用解析、设备在线状态覆盖范围和可选的设备 SEQ 回执存储。设备 SEQ 发送前校验明确设备及队列目标。Redis 入队和外推使用同一校验。

```rust
use mp_im::push::delivery_bridge::{ProtocolPushBridge, PushPresenceCoverage};
use mp_im::updates::traits::push_delivery::PushDeliveryBridge;

let bridge = ProtocolPushBridge::new(message_server, normalize_app, PushPresenceCoverage::Local, receipt_store);
bridge.deliver_push(&notification)?;
```

`mp-im::push::redis_cluster::attach` 接受上述本机推送桥、集群配置与本机 P2P 回调，返回跨节点桥和任务句柄。启用 `redis-cache` 后可直接使用。停机时调用 `RedisPushTasks::shutdown`，停止队列接收、发布和订阅，并等待已开始的同步本机投递结束。

```rust
use mp_im::push::redis_cluster::attach;

let (bridge, tasks) = attach(redis_config, local_push, local_calls);
// During protocol shutdown, after stopping new calls:
tasks.shutdown().await;
```

PostgreSQL 写入在事件所属租户内提交。自动重放需要账号可在事务内切换为 `ab_im_worker`，使用 `WITH INHERIT FALSE, SET TRUE` 授权。普通列表、取出和清理按连接原有的 RLS 权限执行。运行时账号无需 schema `CREATE` 权限。 [数据库角色配置](../ops/deployment.md#独立-im-网关)

自动重放调用 `list_replay_due` 获取到期记录，在 `claim_replay` 成功后执行，并以 `finish_replay` 条件提交结果。自定义仓储需实现条件领取和写回。120 秒后其他 worker 可接管中断的领取；已被接管的旧领取再写回时返回未更新。

```sh
cargo test --locked -p mp-im --features server --lib updates::event_bus::dead_letter
```

```rust
use mp_im::updates::event_bus::dead_letter_postgres::new_sql_store;

let dead_letters = new_sql_store(pg_pool)?;
let due = dead_letters.list_due(now_unix_seconds, 100)?;
```

`routing::update_state::UpdateStateManager` 维护内存中的账号 PTS/SEQ、设备 QTS 和频道 PTS。调用方可注入默认应用的解析器。`mp-server` 的兼容入口继续使用平台配置，Rust 调用路径和已有范围语义随适配器保留。

内存账号状态和 PTS 队列按应用 ID 与账号 ID 隔离。发起方在同一应用调用 `next_state_for_app_user`、`record_update_for_app_user` 及 `updates_since_for_app_user`。异步消费者用事件自带的应用 ID 推进位置。例如账号 75 在应用 9 产生两条更新，在应用 10 产生一条更新。两端的 PTS 分别为 2 和 1，差量各自只返回本应用的更新。

`routing::models` 提供兼容投递消息。`routing::ordering::MessageOrderingManager` 管理进程内排序、去重和定期清理。`routing::offline::OfflineMessageHandler` 通过 `OfflineMessageStore` 加载、写入、更新和删除持久队列记录。两个组件释放时取消各自的后台任务。兼容的构造入口接受原有 PostgreSQL 或 ScyllaDB 消息仓储。

`routing::router::MessageRouter::new(config, host)` 接受 `Arc<dyn MessageRouterHost>`。宿主提供连接目录、协议账号映射、授权与投递。比如发送到角色 `support` 时，路由合并 `support` 与 `role:support` 的订阅者。接收权限与实际投递共用映射后的协议账号，首条消息经排序去重后立即投递。释放路由时取消队列清理任务。

`routing::authorization::can_send_in_domain(host, sender_id, target, Some(app_id))` 从已验证应用校验发送目标。宿主实现 `MessageAuthorizationHost`，提供活动账号的租户、频道及群聊成员关系和在线订阅。明确应用的频道地址采用 `channel:7:42` 这样的完整范围。HTTP 入口和宿主策略共用 `scoped_channel_target`，频道成员仓储同时接收应用和频道 ID。历史无应用调用可以使用原有频道地址。 [独立调用示例](../../../crates/mp-im/src/routing/authorization.rs) [平台接线](../../../crates/mp-server/src/services/message_auth.rs)

兼容权限集成可通过 `routing::permission_integrator::PermissionIntegrator::new(config, Arc::new(host_authorizer)).await?` 使用。宿主实现 `LegacySenderAuthorization`，提供发送方对目标的授权。集成器继续校验消息类型、目标及附加策略。比如 `add_permission_policy(42, "message:direct", "send")` 添加的规则可通过同样的字段删除。诊断列表中的对应文本为 `42:message:direct:send`。 [独立接入测试](../../../crates/mp-im/src/routing/permission_integrator.rs) [平台适配](../../../crates/mp-server/src/messaging/permission_integrator.rs)

`routing::connection_manager::ConnectionManager` 随 `mp-im/websocket` 提供兼容连接目录。宿主可用 `ConnectionManager::<()>::new()` 创建目录，或通过 `new_with_metrics` 注入 `ConnectionMetricsSink`。`register_connection_entry` 接收由宿主填入的连接、设备和角色，`with_authorization_session` 接收已验证的应用和授权。按应用查询只返回有有效授权的正常连接。关闭一条授权时按应用、账号和授权 UUID 匹配，保留同设备上的其他授权。 [平台指标接入示例](../../../crates/mp-server/src/messaging/connection_manager.rs)

宿主通过 `prepare_user_delivery` 记录更新，再用 `send_user_delivery` 在已选应用内发送同一包。离线时路由在进程内保存应用、原协议账号及更新包。重投复用包内 PTS 和 SEQ。连接账号重新绑定时，新的映射无法取得旧账号的待发送记录。

`mp_im::routing::broadcast` 接收 `NoticeUpdates` 以分配位置并记录账号或频道差量。账号直发与路由通知共用 `prepare_user_notice`，频道通知按 `ChannelTopic` 分配并只记录一次。例如相同协议账号和设备同时连接应用 7、8，向应用 7 广播只推进应用 7 的差量位置，实时通知也只发到应用 7。分配失败直接返回错误。记录保留 64 位位置，旧版线上的消息 ID、PTS 和 SEQ 按字段宽度限幅。 [接入示例](../../../crates/mp-im/tests/notice_broadcast_contract.rs)

路由每秒检查待重投队列。到达退避时间后，`MessageRouterHost::user_delivery_is_ready` 确认原应用和账号有可推送的连接。兼容宿主复用 Wire2 注册表的正常连接筛选和 v2 同步门禁。离线及未就绪的记录继续等待。宿主停止协议服务前回收重投任务。`process_queued_messages` 仍提供显式尝试入口。

宿主可以用 `protocol::dh_config::MessagesGetDhConfigHandler::new(check_scope)` 注册 `messages.getDhConfig`。例如，兼容宿主把 `check_scope` 接到 `routing::tenant_scope::require_tenant_app_scope`，先从已认证连接取账号、租户和宿主，再查询平台映射。共享处理器只有在映射校验成功后才解码参数。已缓存版本 1 且请求 256 字节随机数据时，返回携带 256 字节数据的 `MessagesDhConfigNotModified`。

`protocol::init_connection::InitConnectionHandler` 负责 `initConnection` 的授权范围检查、64 KiB 请求上限、只读嵌套调用和响应编码。生产白名单仅包含 `messages.getDhConfig`。嵌套查询使用外层请求的认证上下文和独立取消令牌。查询成功后，处理器调用 `InitConnectionProfileWriter` 写入设备资料，再返回嵌套响应。

宿主用 `InitConnectionHandler::new_deferred` 注入资料写入器、白名单和超时。注册 RPC 后，将最终注册表的 `Arc` 交给 `bind_registry`。处理器只持有注册表的弱引用。兼容宿主通过 `NestedQueryDispatcher` 复用原注册表，并通过 `DeviceProfileRepository` 校验及写入资料。 [独立接入示例](../../../crates/mp-im/src/protocol/init_connection/tests.rs)

`mp-im-gateway` 在共享 RPC 注册表装配 `initConnection` 和 `messages.getDhConfig`。两个方法要求已认证的 Wire2 会话。DH 查询用会话中的租户和应用匹配启动时验证的宿主列表。客户端嵌套请求中的 `app_id` 只保留在报文里。 [真实 WSS 接入示例](../../../crates/mp-server/tests/im_platform_device_id_postgres_test/standalone_process.rs)

`mp-server` 的 `MP_ROLE=im` 提供兼容入口。独立可执行文件 `mp-im-gateway` 装配 Wire2、PostgreSQL 平台授权和 Redis 投递。兼容入口的统一启停与独立镜像继续按 F5 验收。 [F5 D1.1](../../../openspec/changes/f5-im-p2p-runtime/design.md#d11-独立网关与业务协议包)

`mp-im::protocol::Wire2Gateway` 应用同一份宿主映射完成 Noise 能力协商，再把映射交给调用方的凭据验证器。每个网关持有一个会话编排器和本地恢复缓存。启用 `postgres` 时可以注入 `PostgresResumeStore`，通过租户事务保存已断开的 v2 会话，并借助迁移定义的函数完成一次性兑换与过期清理。`mp-server` 仍负责选择平台或旧版凭据验证器，并提供 PostgreSQL 连接池。

## 2b. 平台 IM 表（迁移 0102，仅 feature im）

```sql
CREATE SCHEMA IF NOT EXISTS mp_im;
CREATE TABLE mp_im.user_map (mp_user_id uuid PRIMARY KEY, tenant_id uuid NOT NULL, im_user_id bigint NOT NULL UNIQUE, created_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE mp_im.miniapp_bot (miniapp_id uuid NOT NULL, im_app_id bigint NOT NULL, tenant_id uuid NOT NULL, im_user_id bigint NOT NULL UNIQUE,
  PRIMARY KEY (miniapp_id, im_app_id));
CREATE TABLE mp_im.session (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL, user_id uuid NOT NULL,
  kind text NOT NULL CHECK (kind IN ('support','notify')), im_chat_id bigint NOT NULL, state text NOT NULL DEFAULT 'open' CHECK (state IN ('open','closed','banned')),
  last_message_at timestamptz, UNIQUE (miniapp_id, user_id, kind));
```

三表通过 `tenant_id` 自动纳入 `rls.sql`。IM 迁移启用时由统一角色脚本授予 `mp_im_app` 写权限、`mp_im_readonly` 读权限与 `mp_im_worker` 的 worker 权限。推送凭据由 `mp_identity.push_credential` 持有，IM 模块只读。

## 3. 身份映射

IM 协议世界的主键是 `(app_id: i64, user_id: i64, device_id: i64)`。映射规则：

| 平台对象 | IM 对象 | 映射 |
|---|---|---|
| 宿主 App `host_app` | 协议 `app_id`（i64） | `ab_im.tenant_app_id_mappings(tenant_id, app_id, ab_app_id = host_app.id, environment)`：每个启用 IM 的宿主 App（按环境）分配一个协议 app_id（序列分配，正数）；`TenantTx::run_for_app` 据此解析租户 |
| 终端用户 `mp_user` | 协议 user_id | `mp_im.user_map(mp_user_id uuid PK, im_user_id bigint UNIQUE, tenant_id)`。首次签发时分配，资料按请求从 `mp_auth.mp_user` 读取 |
| 小程序 `miniapp`（客服 / 通知身份） | 协议"机器人用户" | 每个启用 `im.session` 的小程序在每个宿主协议 app 下有一个 bot user：`mp_im.miniapp_bot(miniapp_id, im_app_id, im_user_id)` |
| 设备 `device_key` | 协议 `device_id` | SDK 建连前通过 `POST /oauth2/im:credentials` 换取协议凭据。认证接受已绑定用户的设备会话 `Device mpdv_…`，或包含 `im.session` scope 的用户 token `mpat_`。 |

会话：客服会话 = (`miniapp_bot`, `im_user`) 的单聊 chat；通知会话 = 同一对的只读频道语义（服务端设置 chat 属性 `kind=notify`，用户端发送被拒）。会话键 `session_ref = mp_ses_` + base32(`mp_im.session.id`)（`mp_ses_` 前缀待登记到 `ids-time-config.md` §1）。

操作账号使用 `DATABASE_URL`，需要 `mp_identity_worker` 与 `ab_im_app` 两个角色。启用沙箱宿主时运行 `mp-server im enable-host host_example --env sandbox`，成功回执类似 `host_example:sandbox:42`。重复执行会得到已有映射及同一个 ID。`production` 独立分配。

`register_platform_device_id` 接受已验证的设备键 UUID 和对应租户的 32 字节密钥，按 ADR-0001 对 `"imdev\0"` 与 UUID 网络序字节做 HMAC-SHA256。MAC 前 8 字节按大端解释并清最高位，0 映射为 1。测试密钥由 32 个 `0x31` 字节组成，设备键 `00000000-0000-0000-0000-000000000001` 派生出 `2331334919312116945`。已登记设备继续使用原绑定，并发首次登记使用同一个 ID。

迁移 0125 将全局平台用户计数器保存在 `ab_im.protocol_id_allocators`，分配时跳过已用的旧版账号、机器人和平台 ID。认证服务在租户事务内调用 `ProtocolIdAllocator::allocate_platform_user_id_in_tx`。指定有效租户与有效平台主体后，返回同一映射的 IM 用户 ID。主体不存在、停用或属于其他租户时无分配结果。

例如，宿主 701 的平台用户修改昵称后，认证连接用原 IM 用户 ID 调用 `users.getFullUser` 即可读取新昵称。独立与兼容入口按已验证的平台会话范围执行资料限界查询。宿主型账号须属于该宿主，原生账号须满足宿主资料可见性规则。两种网关均对平台会话范围外或不可见的资料返回 404，成功时返回协议用户 ID 和展示姓名。兼容宿主按当前应用读取平台会话的本地在线状态，并对旧账号身份保留原资料回源。 [WSS 调用示例](../../../crates/mp-server/tests/im_platform_device_id_postgres_test/standalone_delivery.rs) [兼容入口实库合同](../../../crates/mp-server/tests/im_platform_device_id_postgres_test.rs)

独立网关在资料授权后查询当前应用下可接收更新的在线设备。完整跨节点视图有设备时返回 `UserStatusOnline`，`expires` 为服务器观测时间加 30 秒。完整视图为空时返回 `UserStatusOffline`，`was_online = 0` 表示没有最后上线时间。节点缺答、注册表降级或查询超时时仍返回资料，省略 `User.status`。查询最多等待一秒。SDK 仅在精确资料查询公开状态，在线到期字段转换成 epoch 毫秒。 [网关实现](../../../crates/mp-im/src/protocol/user_profile/postgres.rs)

兼容宿主通过 `mp_im::protocol::legacy_account::LegacyAccountHost` 装配 `account.updateProfile`、`account.checkUsername`、`account.updateUsername` 和 `account.deleteAccount`。旧账号更新姓名后，以仓储保存的展示字段和原协议账号生成响应。软删除成功后才清理本地连接和映射。平台会话调用这四个兼容入口时返回 501，平台资料修改和账号生命周期通过各自的平台服务办理。 [宿主接线](../../../crates/mp-server/src/messaging/message_ops_handlers/account.rs) [调用示例与范围合同](../../../crates/mp-server/src/messaging/message_ops_handlers/tests/account.rs)

兼容相片目录由 `mp_im::protocol::legacy_photo::LegacyPhotoHandlers` 按原次序提供五条方法。`LegacyPhotoHost` 接入旧账号映射和头像引用仓储。例如，旧账号以文件号 `9101` 上传头像时保存 `photo:9101`，返回 `PhotoEmpty` 和相片号 `9101`。平台会话调用这些旧入口返回 501。联系人相片上传在目标为当前旧账号时写入公开头像，目标为其他账号时返回 403。 [相片调用示例](../../../crates/mp-server/src/messaging/message_ops_handlers/tests/account.rs) [方法目录](../../../crates/mp-im/src/protocol/legacy_photo.rs)

`mp_im::protocol::account_methods::CompatibilityAccountHandlers` 组装 35 条账号及资料方法。宿主注入账号资料、隐私、黑名单和相片处理器。尚未实现的通知设置、电话与邮箱验证、授权管理和账号密码等方法在认证及解码后返回 501。平台会话调用 `account.getTmpPassword` 时返回 501，平台设备凭据仍由 Auth 签发。 [目录](../../../crates/mp-im/src/protocol/account_methods.rs) [宿主注册示例](../../../crates/mp-server/src/messaging/message_ops_handlers/registration.rs) [生产目录回归](../../../crates/mp-server/src/messaging/message_ops_handlers/tests/registration.rs)

`mp_im::protocol::fallback` 组装 146 个消息候选项和 56 个杂项候选项。宿主传入方法描述符和注册回调。例如，宿主注入 `messages.getInbox` 后使用该处理器，同一消息目录的其他回退入口仍使用原 501。杂项注册只选择声明为不支持的方法，并跳过宿主交给原生设备令牌处理器的入口。 [共享目录合同](../../../crates/mp-im/src/protocol/fallback/tests.rs) [宿主信封注入](../../../crates/mp-server/src/messaging/messages_stub_handlers.rs) [宿主杂项注册](../../../crates/mp-server/src/messaging/misc_stub_handlers.rs)

兼容网关的 RPC 清单门禁核对共享目录的候选项及宿主的实际装配。`acceptEncryption` 和 `requestEncryption` 由共享消息回退目录保留。两个设备令牌方法随清单切换到原生处理器，注册返回的方法 ID 传给共享杂项回退进行排除。 [RPC 清单合同](../../../crates/mp-server/tests/rpc_stub_inventory_contract_test.rs)

### 3.1 设备会话换取 IM 凭据

授权中心用 `Device mpdv_…` 查找当前有效的设备会话，并按服务配置的 `production` 或 `sandbox` 环境选择同宿主的 IM 应用。迁移 0126 在一次租户事务内复核会话，绑定不透明授权引用，并登记 IM 用户和设备号。JWT 的 `aud` 为 `mp-im`，同一设备会话的签发结果复用授权引用，每次签发生成独立的 `jti`。剩余设备或宿主会话不足 900 秒时缩短 JWT，有效期通过 `expires_in` 返回。

返回包括 WSS 地址、十六进制 Noise 静态公钥和协议版本 `"2"`。设备证书在 P2P 启用时随响应下发。P2P 停用时继续签发 IM JWT，响应省略证书。

生成 SDK 自身的 X25519 Noise 静态密钥，并用已登记的 Ed25519 设备密钥签署 `mp-kernel::im_device_proof::signing_input` 定义的字节。依次拼接 `mp-im:wire2-device-key:v1`、一个零字节、完整 `mpdv_` 的 SHA-256 摘要和原始 X25519 公钥。请求头使用十六进制编码，公钥 64 字符，签名 128 字符。缺失或无效证明返回 3411 `device_proof_invalid`。

```sh
curl --request POST "${OAUTH_BASE_URL}/oauth2/im:credentials" \
  --header "Authorization: Device ${DEVICE_SESSION}" \
  --header "X-Wire2-Device-Key: ${WIRE2_DEVICE_KEY_HEX}" \
  --header "X-Wire2-Device-Proof: ${WIRE2_DEVICE_PROOF_HEX}" \
  --header 'Content-Type: application/json' --data '{}'
```

授权中心进程用 `IM_WIRE2_ENDPOINT` 启用签发服务。设置 `IM_WIRE2_SERVER_PUBLIC_KEY` 为目标网关当前公钥并用 `IM_CREDENTIAL_ENVIRONMENT` 指定环境，默认 `production`。同进程运行 Wire2 时会核对公钥一致。将 32 字节独立签名密钥的 KMS 信封编码为 Base64 后写入 `JWT_SECRET_IM`，并通过 `IM_JWT_WRAP_KEY_REF` 选择解封密钥。租户派生与设备证书继续使用 `KMS_TENANT_KEY_WRAP_REF` 和 `DEVICE_CERT_SIGNING_KEY_REF`。返回设置 `Cache-Control: no-store`。

平台 Wire2 网关配置同一 IM JWT 密钥，通过 `MP_WIRE2_ENVELOPE_V2_HOSTS` 将握手 `app_ref` 映射到对应的租户及 `im_app_id`。首连、重认证及恢复均核对原 Noise 公钥，并通过 0127 授予 `ab_im_app` 的受限查询读取当前设备会话、宿主会话与用户映射。平台 `im_device_id` 保持租户 HMAC 派生规则。

同一连接完成平台认证时，在线索引把它从 Noise 临时设备号迁移到平台设备号。连接记录和按设备、账号查找的索引在同一个连接写锁内更新。设备有多个连接时，当前出口断开后使用仍在线的同设备连接，最后一条连接关闭后移除设备。推送继续按连接各自的应用、授权会话和角色筛选。

配置 `JWT_SECRET_IM` 的网关只接受平台签发的 `mp-im+jwt`。该网关也会拒绝切换前保存的旧授权恢复令牌。平台凭据首连被拒时，客户端先收到 Wire2 拒绝状态，再收到 WebSocket 策略关闭帧。存储暂时不可用时，客户端会收到 `UNAVAILABLE`，建议 1000 毫秒后重试。

IM 换凭据拒绝未绑定用户、已吊销设备或会话、未开通 IM 的宿主和禁用 `im.session` 的租户。租户暂停时，0128 仅按提交的未到期设备令牌识别其租户，返回 HTTP 403 与 1301。五类拒绝均无新增 IM 用户、设备与授权引用。

### 3.2 用户令牌换取 IM 凭据

`Bearer mpat_…` 与 `X-Device-Session: mpdv_…` 必须属于同一租户和终端账号。设备公钥证明沿用 §3.1 的签名输入。小程序须获准在该设备对应的宿主运行，且用户同意、访问令牌和小程序批准范围均须包含 `im.session`。有效令牌缺少范围返回 HTTP 403、3801 `scope_required`。

```sh
curl --request POST "${OAUTH_BASE_URL}/oauth2/im:credentials" \
  --header "Authorization: Bearer ${ACCESS_TOKEN}" \
  --header "X-Device-Session: ${DEVICE_SESSION}" \
  --header "X-Wire2-Device-Key: ${WIRE2_DEVICE_KEY_HEX}" \
  --header "X-Wire2-Device-Proof: ${WIRE2_DEVICE_PROOF_HEX}" \
  --header 'Content-Type: application/json' --data '{}'
```

迁移 0129 为访问令牌分配独立的不透明授权引用。JWT 用 `auth_session_id` 指向该访问令牌，并用 `device_auth_session_id` 指向提交的设备会话。令牌的有效期受两份凭据及相关授权的最早到期时间约束。首连、重认证和恢复会重新读取两份凭据及当前小程序授权。撤销其中任何一份都会使后续认证失败。

### 3.3 Wire2 旧账号入口退役

网关已移除旧注册、登录、验证码、passkey、Web token 导入、bot 登录和旧令牌续期等 27 个方法的注册。客户端调用这些旧编号时，Wire2 返回 `METHOD_NOT_SUPPORTED`（12）。未认证连接也收到同一错误，调用不会进入业务处理器。

SDK 通过 OAuth 换取平台 IM 凭据，再通过握手或 `wire.Authenticate` 认证。已认证的 `auth.logout` 和 `auth.logOut` 继续处理会话退出。

兼容宿主通过 `mp_im::protocol::account_session` 接入上述两个登出方法和 `account.setAuthorizationTTL`。`AuthLogoutHandler` 与 `UkAuthLogoutHandler` 共用一个 `SessionLogout`，从网关已绑定的连接提取会话。宿主确认撤销及 outbox 已持久化后，前者返回空应答，后者返回 TL `auth.loggedOut`。`AccountSetAuthorizationTtlHandler` 使用 `AuthorizationTtlAuthority`，先复核当前租户与应用映射，再解码并写入该授权账号的策略。例如设备已绑定到应用 A，在应用 B 的映射校验失败时，网关返回 403，策略仓储不会收到写入。其他宿主可注入自己的授权仓储后注册这些方法。 [独立接入示例](../../../crates/mp-im/tests/account_session_contract.rs)

平台同时退役了 `matchmaking.create` 至 `matchmaking.search`（500–506）、`bots.sendCustomRequest` 和 `bots.getBotCommands`。例如，旧客户端在 Noise 会话建立后发送方法 500，兼容网关和独立网关均返回 Wire2 状态 12 `METHOD_NOT_SUPPORTED`。原匹配 HTTP 路径返回 404。协议文件保留这些编号，数据库升级沿用现有迁移。

旧应用层预密钥和秘密聊天 RPC 沿用同一退役响应。调用 `e2ee.getKeyBundle` 或 `messages.sendEncrypted` 会收到状态 12。私聊使用 Noise 加密传输和普通消息信封，设备间加密数据使用证书 P2P 的直连或邮箱。

旧机器人管理、贴纸和 GIF 方法也使用状态 12。例如，待认证连接调用 `bots.addPreviewMedia`、`stickers.createStickerSet` 或 `messages.getSavedGifs` 都会收到 `METHOD_NOT_SUPPORTED`。平台小程序机器人通过客服和通知入口发送，通用表情与消息反应沿用现有路由。

旧联系人和资料占位 RPC 及四个 Feed 方法也返回状态 12。例如，`contacts.acceptContact` 与 `feed.bindMessage` 在两种网关均返回 `METHOD_NOT_SUPPORTED`。历史 `/feed/*` HTTP 入口返回 404。向 `messages.sendMedia` 或 `messages.sendMultiMedia` 传入 `InputMediaFeed` 时，兼容网关在写入前返回 400。平台范围内的 `users.getFullUser` 继续提供资料查询。

频道管理、频道专属已读和论坛方法也返回状态 12。例如，`channels.getFullChannel` 与 `messages.reorderPinnedForumTopics` 均为退役方法。旧发现与推荐 HTTP 路径返回 404。通用消息历史与兼容的频道补差继续使用各自的授权和仓储。

通用消息路由使用 `mp_im::routing::topic::ChannelTopic` 解析 `channel:7:42`。示例中的宿主应用 ID 为 `7`，频道 ID 为 `42`。兼容入口以这两个 ID 查询频道权限，消息历史和 `updates.getChannelDifference` 复用相同的应用范围。

旧机器人账号、联系人申请、入群申请和论坛仓储已退役。数据库继续沿用原迁移保存历史行。Scylla 快照把旧入群申请和论坛对象作为原始 JSON 保存，更新群聊计数器时也会保留对象里的扩展字段。当前联系人入口只读取已接受的关系，平台镜像继续由平台维护。

## 4. 授权与配额

历史独立账号计费服务已从兼容网关退役。旧 `BILLING_*` 环境变量不参与网关启动或生产环境校验。私聊和文件使用平台认证、数据校验与各自仓储规则，P2P 邮箱继续按应用和收件账号限制密文用量。下文的小程序服务端发送套餐规则属于平台侧。

- 用户侧：SDK 进入小程序客服页前，小程序必须已获 `im.session` scope（consent）；无 → `ImSessionNotAllowed`（3801）。用户撤销 consent → 撤销链 R1 附加动作：关闭该会话（不删历史，用户端隐藏）。
- 套餐：`im_tier=none` → 所有 IM 接口 `ImDisabled`（3800）；`max_messages_month` 由 `QuotaGuard::reserve(MessagesMonth, 1)` 在开发者服务器发送路径计数（用户发的消息不计），超限 `ImQuotaExceeded`（3802）。
- 租户可在 `auth_policy.disabled_scopes` 中禁用 `im.session`（撤销链 R6）。

## 5. 开放 API

`POST /v1/open/im/messages:send`（client token，scope `im.session`）`{openid, content{type:"text"|"card", text?, card?{title, desc, page_path, thumb_file_ref?}}, request_id}`：

1. feature 关闭时，`/v1/open/im` 和其子路径由 fallback 返回 HTTP 404、`code=3800`、`error_key=error.im.disabled`。
2. `openid → user_id`（`openid_mapping`）；该用户对本小程序 consent 含 `im.session`，否则 3801。
3. 文本 ≤ 2000 字符；card 的 `page_path` 必须在最新 online 版本 `pages` 中。
4. 内容审核钩子（§6）同步执行。
5. 选择宿主协议 app：用户最近活跃的设备所属 `host_app`（`device_key.last_seen_at`）；用户在多宿主时向每个有 bot 映射的宿主各发一份（v1 简化：只发最近活跃宿主）。
6. 通过 `IntegratedMessagingService` 的服务端发送路径写消息（`TenantTx::run_for_app`），离线用户走 `push_bridge` 推送；返回 `{message_ref, session_ref}`。
7. `QuotaGuard::reserve(MessagesMonth)`；analytics `ImMessageSent`。

`POST /v1/open/notify:send` 写入通知会话，`content.type` 仅允许 `card`。每个小程序对每个用户每日最多发送 20 条。feature 关闭时同样返回 HTTP 404 和 `code=3800`。

用户发来的消息（客服会话）→ webhook `im.message.received{openid, session_ref, message_ref, text}`（`mp-notify`）；开发者通过 `messages:send` 回复。

## 5a. 消息信封 v2 协议

Rust 服务端和 SDK 使用 `mp-im-protocol` 生成的共享类型。信封、设备收件箱条目和更新联合类型位于 `proto/types.proto`，请求与响应位于 `proto/message_envelope.proto`。字段取自 zymi-windows `a352bf1`，架构与同步设计见 `6e3c868` 的 `docs/zymi-web-cloud/`。

| wire2 方法 | 方法号 | 请求 → 响应 |
|---|---:|---|
| `messages.send` | 820001 | `MessagesSendRequest` → `MessagesSendResponse` |
| `messages.getInbox` | 820002 | `MessagesGetInboxRequest` → `MessagesGetInboxResponse` |
| `messages.ackInbox` | 820003 | `MessagesAckInboxRequest` → `MessagesAckInboxResponse` |

`UkUpdate.kind` 的 860–864 分别携带消息、频道消息、设备收件箱、账号状态与清除对话更新。v2 的 `pts`、`seq`、`qts`、`conv_seq` 为 64 位。`updates.getDifference` 已追加账号位点和设备收件箱响应字段，V1 请求使用既有同步契约。已认证连接调用尚未协商的 v2 方法时返回 501。宿主能力协商随同步存储、收发事务与客户端联调完成后启用。

已协商 v2 的主连接完成首次同步后，可调用 `messages.send`（`820001`）发送同一文本私聊中的 1–30 条消息。每个信封携带规范 `dm:<lo>:<hi>` 和不同的非零 `random_id`。例如同一批次返回 `conv_seq=1,2` 时，发件者和收件者各自的 PTS 都连续前进 2。重试整批返回原来的会话序号、时间和发件人 PTS，并标记 `duplicate=true`。部分重叠或载荷发生变化时返回 409。

迁移 0116 新增 `im_conversations`、`im_messages`、`im_envelope_dedup` 和 `im_dialogs`。受限 IM 应用角色通过 `plain_dm_allowed` 校验账号在当前宿主是否可达。会话头、双方会话列表、消息、回执及账号 PTS 在同一个 PostgreSQL 事务提交。提交完成后投递在线通知，差量读取从持久 PTS 日志取得 `UpdateMessage`。

`mp-im/postgres` 提供这组事务与 Wire2 业务处理器。装配时提供受限 PostgreSQL 池、配额检查和已提交 PTS 的投递回调。兼容宿主把这三个处理器加到原有方法清单，并通过 `envelope::rpc::sync` 服务 v2 的首次同步与差量。调用顺序是校验会话和消息、检查配额、提交数据库事务、投递在线更新。

```rust
for handler in mp_im::envelope::rpc::message_handlers(pool, check_quota, publish_committed_pts) {
    message_server.rpc_server_mut().register_handler(handler);
}
```

网关构建读取历史 RPC 清单和信封 v2 清单。三条信封方法由生成目录提供名称、认证和写操作标记，协议启用前的占位处理沿用同一目录。

运行 `cargo run -p mp-im-protocol --example message_envelope` 可编码并读回一个明文 DM 批次，输出方法号 820001。

设备收件箱的 PostgreSQL 读取入口是 `mp_im::envelope::inbox::read_device_inbox`。调用方传入服务端验证的 `AuthSessionScope`。仓储核对 app 与租户绑定，按设备读取 `after_qts < qts <= head_qts`。默认每页 100 条，最大 500 条。如果当前页后还有条目，`covered_qts` 指向本页末尾，否则等于查询捕获的 `head_qts`。例如上界为 20，队列仅有 15 和 17，按每页 1 条从 14 开始查询，前两页的 `covered_qts` 依次为 15 和 20。

`ack_device_inbox` 接收可信连接记录的已交付上界。确认 17 时，若当前连接只交付到 15，仓储返回 `QTS_ACK_BEYOND_DELIVERED`。合法确认在同一事务中锁定设备、清理条目并更新游标。重试已确认的位置返回 0，其他设备仍引用的载荷继续保留。wire2 在首次同步成功入队后初始化本连接的交付位置，在收件箱或 v2 差量响应成功入队后按覆盖位置推进。快照恢复带回的已确认位置低于本连接已交付位置时，连接保留较高位置。

`mp_im::envelope::sync` 提供 `has_sync_baseline` 和 `record_sync_baseline`。同一授权 UUID 重连后可以读取已有基线。设备登录获得新授权 UUID 时建立独立基线。并发调用首次同步时只有一次会返回“新建基线”，供后续连接生命周期发布一次设备就绪事件。

`read_account_state` 在同一个 PostgreSQL 查询快照中读取账号的 `seq`、保留位置和最新状态条目。同一账号的已认证设备读取同一序列。客户端位置低于保留位置时，返回需要重新获取快照的结果。默认每页 500 条，最大 1,000 条，状态墓碑携带删除标记和修订号。

`read_account_pts(conn, scope, after_pts, limit, config)` 在同一个 PostgreSQL 查询快照读取账号队列头及其范围内的更新。调用方传入已验证的租户、宿主和用户范围。分页沿用 `get_difference_page_size` 与 `max_pts_gap` 配置，上限为 1,000 条。仓储读取额外一条判断下一页，并校验 `pts_count` 描述的区间连续。旧记录的 `NULL pts_count` 按 1 处理。例如位置 30、队列头 33，连续更新的结束位置为 31、32、33，每页限 1 条时，首个 `Page` 返回 `covered_pts=31`、`head_pts=33`、`has_more=true`。缺少位置 32 的更新时返回 `TooLong`，要求重新获取快照。

`read_envelope_difference(conn, scope, from, limits, config)` 使用只读的 `REPEATABLE READ` 事务检查授权基线、捕获三条队列的边界并分页。同一授权重连可续拉，新授权需要先完成 `getState`。超前游标按 PTS、SEQ、QTS 的顺序报告。SEQ 低于保留位置时直接要求快照。快照恢复位置包含账号最新 PTS、SEQ 和设备已确认 QTS。例如设备队列头为 24、已确认位置为 17，要求快照时返回 QTS 17，恢复后可继续读取待确认条目。

`messages.getHistory` 支持 PostgreSQL 中已有的明文私聊。处理器验证认证租户的宿主绑定，查询同时限定租户、宿主、请求账号和对端账号，并按协议消息 ID 倒序分页。例如账号 30 读取与账号 11 的私聊，传 `offset_id=82, min_id=50, limit=20` 时，只返回这两个账号互发且 ID 在 51 到 81 之间的消息，每页最多 20 条。已删除的墓碑和其他对话的消息不进入结果。首次同步之前已写入的私聊可通过该 API 读取。

`messages.getDialogs` 的 PostgreSQL 会话快照和顶部消息读取使用宿主的租户事务。账号 30 在宿主 9 首次同步前已收到账号 11 的明文时，列表对应的 `PeerUser`、`top_message` 和响应 `messages` 使用宿主 9 的同一条消息。该宿主无可见会话快照时，首页回退从请求宿主的旧消息重建私聊列表。

T-P2-02 服务端验收使用测试注册的 `DeviceReadyHook` 和实际旧版明文发送。首次登录的 `getState` 返回 `pts=1` 时，第一条欢迎消息只出现在列表及历史中。该授权的回调随后发送第二条消息，实时推送和从 `pts=1` 发起的差量携带同一消息，账号位置为 2。提交后重试返回原消息 ID，同设备新授权从 `pts=2` 开始并发送独立消息。

在迁移过的 PG17 测试环境中运行以下命令复验。

```sh
cargo test --locked -p mp-server --features im,redis-cache --test im_send_atomic_postgres_test \
  should_publish_the_same_welcome_through_push_and_difference_once_per_login
```

现有 SDK 从本地状态恢复时，在 `updates.getDifference` 请求携带 `seq`。差量将欢迎消息写入并推进 PTS 到 2 后，实时包中的同一条 `UpdateNewMessage` 会被过滤。若同包含有 PTS 为 3 的新消息，仍写入并通知一次。`seq=0` 的包保留已存 SEQ。如果包带下一个有效 SEQ，即使内含消息已由差量写入，也会推进该 SEQ。

```sh
cargo test --locked -p mp-sdk-core --features im --lib \
  should_discard_a_covered_welcome_push_and_apply_the_fresh_update_in_a_mixed_packet
```

SDK 的 `UpdatesStorage::get_updates_state` 与 `save_updates_state` 使用 `LocalUpdatesState`，其账号 `pts`、`qts`、`date`、`seq` 均为 `i64`。`UpdatesSyncManager::initialize` 从存储直接恢复这四个值。例如 QTS `9007199254740993` 保留精确值。旧版 `updates.getDifference` 的 `pts`、`qts`、`date` 字段使用协议规定的 32 位范围，`seq` 字段保留全部 64 位。SQLite 使用原 `INTEGER` 列，redb 旧记录及 WASM SQLite 旧快照在打开时兼容读取。

原生 SQLite 和 WASM 的普通账号差量通过存储批次写入消息、会话、已关闭的缺口及页尾游标。批次内复用现有差量应用器。原生 SQLite 使用写事务及嵌套保存点。WASM 先应用到私有快照，再一次保存并发布。若 PTS 2 写入失败，消息仍不可见，下一次请求仍从 PTS 1 开始。成功提交后，SDK 才推进内存游标并通知监听器。

默认 redb 后端也使用 `UpdatesStorage::try_commit_batch`。差量应用器在一个写事务中依次读写消息、会话、历史缺口及账号游标，批内的查询可以读取本批写入的数据。例如新消息已写入、读取会话时报解码错误时，整个事务回滚。重试成功并重开数据库后，可以同时读取该消息和它的页尾游标。

`UpdatesSyncManager::handle_updates` 也将普通实时包的消息、会话、缺口与账号游标写入同一批次，成功后才通知监听器。例如收到 `pts=2` 和 `pts=3` 的两条消息，写入 PTS 3 失败时，下一次处理同一包仍从 PTS 1 开始。提交后复送这个包只保留原先两次消息通知。

实时推送与差量应用共用账号提交锁。差量请求在途时推送可以继续提交。例如从 PTS 1 拉取期间，推送已将位置提交到 3，晚到的 PTS 2 数据页会改从 PTS 3 请求。以旧基线返回的 `TooLong` 也先用当前位置重新查询，再决定是否重建历史。

Rust SDK 调用方可以在 `WireClientConfig.capabilities` 中提议 `MESSAGE_ENVELOPE_V2`。`ProtocolClientRpcTransport` 按当前已认证连接的协商结果选择同步格式。协商成功后，初始 `getState` 读取完整 `sync_state`，差量请求通过 `from_state` 恢复位置，普通明文页将消息和完整页尾游标原子应用。当前客户端校验普通页能覆盖的所有 PTS，并在遇到尚需队列应用器或快照恢复的结果时保留原游标。

本地 v2 游标使用 `EnvelopeSyncScope`，包含宿主应用 ID、Wire2 SESSION 认证后的账号引用和设备引用。接入方在认证后用同一应用 ID 打开 Updates 存储并调用 `UpdatesSyncManager::initialize`。例如宿主 91 的同一账号有设备 A、B，A 已提交 QTS `9007199254740993`，B 首次打开相同数据库时会请求自己的基线。A 重开时从已提交位置续拉。若 A 换发授权并遇到 `428 SYNC_BASELINE_REQUIRED`，SDK 用 `getState` 建立服务端基线，再以本地位置重试一次。原生 SQLite、redb 和 WASM SQLite 都将 v2 游标按独立范围保存，旧版客户端游标继续使用应用级记录。

接入方通过 `SdkApi::with_updates_runtime` 绑定 `ProtocolClientRpcTransport`，再用 `ProtocolClientRuntime::start_receive_loop` 运行接收循环。支持 v2 的已认证连接收到账号同步 WAKEUP 时，SDK 调用 `updates.getDifference`。例如游标 PTS 为 100，收到 `PUSH_OVERFLOW` 时有一页正在拉取，且该页提交到 105。唤醒接着从 105 补拉。还未处理的唤醒可合并，帧里的提示位置仅用于协议观察者。

同一接收循环可把 `UkUpdate.UpdateMessage(StoredMessage)` 交给 SDK 应用。例如账号的已提交 PTS 为 `2147483668`，文本私聊 PUSH 带 PTS `2147483669` 和会话消息编号 `9007199254740999`，则 SDK 在该设备范围内同时保存消息、会话、历史缺口及新 PTS。监听器在提交后收到消息事件。若写入新 PTS 失败，该消息和会话回滚，下一次补拉从 `2147483668` 开始。普通文本 PUSH 会推进 PTS，其他队列位置沿用当前记录。

`updates.getDifference` 在 `other_updates` 返回同一种信封；旧消息投影位于 `new_messages`。SDK 以信封自带的 PTS 定位，按顺序把旧投影填到其余位置。例如从 PTS 100 请求，页尾 PTS 为 102，旧投影有一条且信封的 PTS 为 102，则按 101、102 应用两条消息。若该页在途期间实时 PUSH 已提交到 101，本次事务只应用 102，分片的下一次请求从 102 继续。消息和设备游标一起提交，同一会话消息编号的重放复用现有记录。超出页尾的 PTS、非连续 PTS、非法 SEQ 条目和需要 QTS 应用的页都保留原游标。

服务端按实体键合并 SEQ 队列。若请求 SEQ 为 100，返回 `state_entries` 的位置为 103、104、106，则 SDK 按序保存最新条目并把设备 SEQ 提交到页尾 106。同页消息和状态条目一起提交。SDK 调用 `UpdatesStorage::get_envelope_state_entry(&scope, entity_key)` 可以读取原始内联数据、指针或墓碑。相同键的较旧版本不会覆盖更高 SEQ，其他认证设备有独立记录。

实时 `UpdateState` 通过已协商 v2 且同步闸门已打开的主连接投递。SDK 按条目内的 SEQ 校验位置，和同包的 PTS 各自从本地游标推进。例如本地 SEQ 为 100，收到位置 101 时条目可与 PTS 消息一起提交，收到位置 103 时整包转入差量，首个请求仍从 SEQ 100 开始。

`messages.toggleDialogPin` 对已协商 v2、已完成首次同步且已有规范私聊行的账号写入 `dialog:<conversation_id>:pinned`。迁移 0117 为 `ab_im.im_dialogs` 增加账号内的置顶顺序。置顶和重排使用同一个账号事务锁，再依次锁定相关会话行和账号 SEQ。排序与状态条目一起提交。规范 ID 由双方 IM 用户 ID 按升序组成，请求中的显式对端应用 ID 必须匹配认证宿主。

例如用户 30 将与用户 11 的私聊首次置顶，原 RPC 返回 `result=true`。提交后的推送携带键 `dialog:dm:11:30:pinned` 和 protobuf `DialogPinnedState { pinned: true, order: 1 }`，条目修订号等于本次 SEQ。SDK 可从 `get_envelope_state_entry` 读取并解码 `data`。取消置顶后该键合并为 `pinned=false, order=0` 的内联值。错过推送的设备可从 `updates.getDifference.state_entries` 读取最新值。旧客户端、群聊、频道及只有旧会话行的私聊使用原对话置顶路径。

`messages.reorderPinnedDialogs` 支持默认文件夹中的规范私聊。请求顺序去重，第一项获得最高位置。假设当前顺序为 `[11, 12]`，请求 `order=[12], force=false` 会得到 `[12, 11]`。用 `force=true` 请求 `[12]` 会取消 11 的置顶。向 RPC 发出强制空顺序会清空该账号的规范置顶。在待排序范围内只有旧会话时，继续使用旧路径。混合规范与旧会话的排序、请求将规范会话放入非默认文件夹均返回 409。

认证连接协商到 `im.envelope.v2` 后，Rust `AccountSession::messages_reorder_pinned_dialogs` 接受 `MessagesReorderPinnedDialogsRequest { force: Some(true), folder_id: 0, order: vec![] }`。WASM 绑定可调用 `client.reorder_pinned_dialogs([], 0, true)`。其他空顺序仍会在 SDK 参数校验时被拒绝。

重排在同一事务保存受影响的会话行、各自的 `DialogPinnedState` 和最后一个 `dialogs:0:pinned_order` 条目。顺序条目使用 `PinnedOrderState`，记录本次显式重排的规范会话 ID 列表。后续单次置顶和取消置顶以对应会话键的新 SEQ 表达。服务端在提交后按条目发布在线通知，SDK 从各会话键计算显示顺序，也能从差量恢复。

SDK 接入方在 `UpdatesConfig.current_user_id` 中传入当前账号的协议用户 ID。协商 Wire2 v2 后，`SdkApi::get_dialog`、`get_dialog_by_id` 和 `get_dialogs_page` 用当前账号和设备的已提交状态生成本地私聊置顶视图。分页先按投影后的置顶顺序排序，再取 offset 和 limit。例如会话 11 比会话 12 更早更新，但用户 30 的设备收到会话 11 的置顶状态，第一页会先返回 11。取消置顶后，两条会话继续按更新日期排序。

实时推送和差量都在存储批次中生成 `SdkUpdate::DialogUpdated`，成功提交后才通知监听器。同包也更新消息时，已有的会话事件携带此批最终置顶值。已有缓存会话可立即刷新，稍后出现的会话会从保留的状态条目取得置顶值。SQLite、redb 与 WASM 使用已有状态存储格式。后续同步阶段继续接入其他状态实体、指针拉取和 QTS 应用。

新设备完成首次同步后，可通过 `AccountSession::messages_get_dialogs(MessagesGetDialogsRequest::default())` 获取认证账号的 PLAIN 私聊快照。同步闸门关闭时返回 428 `SYNC_BASELINE_REQUIRED`。v2 默认页为 20 条，最大 100 条。响应的 `state`、`items`、`has_more` 和 `next_cursor` 使用补充设计中的原始字段编号。分页按活动时间的毫秒值和规范会话 ID 降序，后续请求原样带上 `next_cursor`。默认文件夹可用 `exclude_pinned` 排除已置顶项。失败的游标解析返回 400 `LIMIT_INVALID`。

服务端先读账号和设备位置，再从同一个只读 PostgreSQL 快照查询会话。会话项带有当前置顶顺序、未读数、已读位置和最新 PLAIN 信封。顶层消息位置保留 64 位。过渡期间首屏可同时携带已有旧会话的 `result`，供欢迎消息等旧发送入口读取。`state` 对应同页的规范会话 `items`。游标续页只读取规范会话。

客户端可用 `AccountSession::messages_get_peer_dialogs` 刷新具体会话。在 `MessagesGetPeerDialogsRequest.peers` 中传入 `InputDialogPeer`，例如账号 30 传入 `InputPeerUser` 11，可在 `items` 中读取 `dm:11:30`。一次最多 100 个请求项，重复对端只返回一次，缺失的规范会话不占用结果行。同步闸门和账号快照与分页共用，响应的 `state`、`items`、`has_more` 分别使用字段 10、11、12，`has_more` 恒为 false。旧草稿接口仍读取字段 1 `result`。Wire2 返回的旧版私聊顶层消息按当前租户、宿主和双方账号筛选。

生产的 `DatabaseManager::dialog_repository` 在启用指标时返回 `ObservedDialogRepository`。它为列表和指定会话快照记录读指标，为置顶和重排记录写指标，并传递后端返回的 `DialogItem` 和 SEQ 条目。

SDK 在完成协商连接的最后一片账号差量后，使用 `messages.getDialogs` 读取首个 20 项的私聊快照。按已认证宿主、账号、设备和对端保存 `DialogItem`，与 `next_cursor` 同批提交。账号 PTS、SEQ 和 QTS 由差量及推送维护。首次同步完成后，运行时独立于账号差量和实时推送逐页读完当前快照，空游标表示完整。重连后再次完成差量时，SDK 从已提交的游标恢复。应用可调用 `sdk.get_dialogs_page(0, 20, 0)` 或 `sdk.get_dialog(1, peer_id)` 读取已提交会话，随后接收 `DialogUpdated`。

发起新的账号差量或离开认证连接时，会话续页暂停。返回的页面须仍属于当前实时同步阶段和认证范围，才可提交记录与游标。后台遇到临时网络错误或 429、502–504 时最多重试两次，之后在下一次成功差量时从同一游标继续。

### Wire2 私聊历史

`messages.getHistory` 接受规范私聊的 `ConversationRef` 和三个可选的 64 位位置。省略位置返回最新消息。使用 `before_conv_seq` 读取比当前位置更早的一页，使用 `after_conv_seq` 读取位置之后最接近的一页，响应按位置降序。使用 `around_conv_seq` 时，以目标位置为界，目标及更早消息占一半向上取整，更晚消息占一半向下取整。默认 50 条，最大 100 条。同一请求最多填写一个位置。

服务端先验证已认证的租户、宿主、私聊参与者和首次同步闸门，再从同一只读 PostgreSQL 快照读取会话头和消息。返回 `top_conv_seq` 及带服务器时间和发送方向的 `StoredMessage`。不存在的私聊对返回空页。旧客户端和旧发送入口使用 `peer` 与原来的协议消息 ID。

独立网关与兼容网关共用 `mp-im` 的会话及历史快照。接入方完成 `updates.getState` 和账号补差后，先用 `messages.getDialogs` 取得当前会话，再将响应项的 `conversation` 与 `top_conv_seq` 分别用作 `messages.getHistory` 的会话和 `before_conv_seq`，获取头消息之前的一页。

兼容宿主同时使用 ScyllaDB 原生仓储和 PostgreSQL 信封仓储时，用 `mp_im::routing::envelope_read::EnvelopeReadRouter::new(legacy, envelope)` 包装同一方法的两个处理器。已协商 V2 的连接使用 PostgreSQL 会话列表。历史和已读按 V2 坐标选择读路径。对端会话带 `session_ref` 或仅查询私聊时进入信封处理器，含旧版群聊和频道选择器时交给原生处理器。旧连接沿用原生处理器。路由保留双方共用的方法号和兼容入口的超时。 [接入示例](../../../crates/mp-im/tests/envelope_read_router_contract.rs)

`messages.getHistory` 使用 `mp_im::routing::history::read::read_message_history` 验证连接的租户、应用和账号，解析请求并选择旧版或 V2 查询。宿主实现 `HistoryReadHost`，提供租户映射校验、授权的群频道仓储和消息投影。V2 查询保持原始 64 位会话坐标，并按已协商连接的同步门控读取。

`LegacyHistoryWindow::new(15, 8, 12, 1)` 表示先选取消息 ID 大于 8 且小于 12 的行，再跳过第一条。私聊将坐标传给按应用与双方账号查询的仓储，使用已分页的返回结果。群组和频道在按消息 ID 排序后应用窗口。回复与未读提及沿用相同的分页规则。 [独立调用示例](../../../crates/mp-im/tests/message_history_routing_contract.rs)

Rust SDK 可调用 `AccountSession::messages_get_history`，在请求里传入 `conversation` 和所需的规范位置。例如收到位置 9,007,199,254,741,000 后，把它作为 `before_conv_seq` 即可排除当前消息并继续往前翻页。响应返回发送者的协议用户 ID 引用。当前仓储提供 PLAIN 私聊时间线，消息注解、历史清理边界和 E2EE 切换点随对应的规范写入任务接入。

迁移 0118 为规范私聊行保存 `reply_count` 和 64 位 `as_of_conv_seq`。`getHistory`、`getDialogs` 与 `getPeerDialogs` 从各自只读快照读取这两个字段，返回在 `StoredMessage.annotations` 中。例如，消息位置 `9007199254741003` 的回复数为 2，最后一次注解位置可为 `9007199254741004`。旧行的两个字段默认都是 0，此时 `annotations` 省略。其他注解由相应写入任务跟踪。

发送规范 PLAIN 私聊回复时，在 `messages.send` 的 `MessageEnvelope.relation` 设置 `REPLY` 和原消息的正值 `target.conv_seq`。例如，回复序号 `9007199254741003` 的位置消息时，可只填写 `MessageKey.conv_seq = 9007199254741003`。服务端按当前租户、宿主和私聊补齐目标作者及 `random_id`，并与新回复、原消息计数、回执及双方 PTS 同批提交。相同关系和载荷的重试返回原回执。改变目标触发 `REQUEST_CONFLICT`，当前会话缺少目标时返回 `MESSAGE_NOT_FOUND`。可选 `reply_quote` 随回复信封保存。

对规范私聊或普通群消息回应时，用 `messages.send` 提交一条 `REACTION`，包含原消息完整 `MessageKey` 和 `ReactionContent { emoji, remove }`。网关按当前账号和原消息位置验证权限，提交后通过 `getHistory` 和各账号的补差事件返回 `MessageAnnotations.reaction_revision`。回应分配独立的关系位置，原消息仍在原历史位置。应用使用 `as_of_conv_seq` 防止较早的历史覆盖最后一次移除。 [受限数据库及 Wire2 示例](../../../crates/mp-im/tests/group_creation_postgres_contract/reaction.rs)

Rust 调用方在当前 Wire2 账号完成基线后，通过 `AccountSession::messages_send` 提交 1 至 30 个规范信封。请求使用当前 `AccountSession` 的已认证传输，成功返回包含完整 64 位消息位置及 PTS 的 `MessagesSendResponse`。该入口要求当前连接协商了 `im.envelope.v2`。

```rust
let receipt = account.messages_send(MessagesSendRequest {
    envelopes: vec![envelope],
    ..Default::default()
}).await?;
```

收到规范 PLAIN 回复时，SDK 将目标的 64 位位置写入本地消息，将可选引用保存在规范信封中。实时和差量批次会比较回复的位置与原消息的 `as_of_conv_seq`。例如，已保存 `as_of_conv_seq = 9007199254741004`，再次收到同一位置的回复时，计数保持为 2。已缓存原消息且回复位置更新时，回复数与原消息注解位置、回复消息和账号 PTS 同批提交。原消息暂未缓存时，SDK 会取消在该回复之前启动、尚未提交的历史页。后续请求从服务端读取最新注解。

应用在首次 Wire2 账号同步后，可调用 `SdkApi::get_envelope_history`，优先使用当前已认证宿主、账号、设备和私聊的缓存。

```rust
let page = sdk.get_envelope_history(MessagesGetHistoryRequest {
    conversation: Some(ConversationRef {
        kind: ConversationKind::Dm as i32,
        user_lo: 11,
        user_hi: 30,
        ..Default::default()
    }),
    before_conv_seq: 9_007_199_254_741_000,
    limit: 20,
    ..Default::default()
}).await?;
```

缓存按 `conv_seq` 保存完整 `StoredMessage`，并记录服务器响应确认的连续范围。回包填满请求上限时，覆盖区间截至返回的最后一个扫描位置。较短页可以确认扫描到会话边界。实时、差量和会话首屏的消息各确认自己的位置，账户同步与历史分页提交各自维护的游标。缓存覆盖足够时，缩小页或切换查找方向可复用区间。请求覆盖不足时，SDK 重新查询这一页。返回页和区间同批写入，冲突的消息身份使该批回滚，重复位置保留 `as_of_conv_seq` 较新的注解。SQLite 使用本地迁移 008，Redb 使用独立表，WASM 快照版本 6 可读取版本 1 至 5。

Web SDK 的 `MessagingClient.getHistory(conversation, query)` 在同一实例上接入规范历史。宿主在 `AUTH_JSON` 提供 `wire2_message_envelope_v2: true`，网关选中 `im.envelope.v2` 后，配置流程使用 Core 完成首轮账号同步。未选中能力的连接沿用已有初始化。`dm:11:30` 中的账号按数值升序，`before`、`after`、`around` 和返回的 `convSeq` 均为十进制字符串。消息内容按协议描述符生成 ProtoJSON，嵌套的 64 位 ID 也使用十进制字符串。当前历史记录没有单独的接收时间，`receivedAtMs` 取 `date_ms`。应用接入示例见 [WASM SDK](../../../sdk/bindings-wasm/README.md)。

Web 规范历史使用可选 `replyCount` 返回已合并的正值回复数，应用可用 `message.replyCount ?? 0` 显示。网络结果、已覆盖的缓存查询和临时断线读取使用同一投影。

Web 运行时在握手前绑定 RPC 使用的宿主 ID。已协商的 Wire2 连接从服务器认证帧获取账号和设备引用，并在内存中记录这一缓存授权。首次会话快照提交后，临时断线或重连期间可继续读取已确认的私聊历史。缺少覆盖时返回 `NotConnected`，连接恢复后可继续正常分页。显式关闭运行时、确认 IM 登出、授权撤销和宿主变化会结束旧缓存授权。新身份通过服务器认证后只使用自己的缓存范围。

规范已读请求沿用 `messages.readHistory` 方法号。请求字段 10 至 13 依次承载 `conversation`、64 位 `max_conv_seq`、可选 `still_unread` 和 64 位 `max_hlc`。收件及已发已读更新的字段 10 至 12 承载 `conversation`、`max_conv_seq`、`max_hlc`。收件更新、已发已读更新与 RPC 回执的 PTS 分别使用原 varint 字段 6、3 和 1，字段值支持 64 位。旧版 `peer`、`max_id` 和原范围内的 PTS 编码继续可读。

PLAIN 私聊在认证且完成首次同步的 Wire2 连接上使用规范 `conversation` 与正值 `max_conv_seq`。例如读取至 `9007199254741003`，请求可直接填写该 64 位值。混合旧坐标、HLC 或未读提示的请求返回 400。请求位置高于会话当前顶层位置时按顶层位置处理，相同或更早的位置返回 `pts_count = 0`。

网关在同一 PostgreSQL 事务按账号 ID 顺序锁定私聊的双方会话行，更新读方的收件位置并重算其剩余未读。对端的已发位置推进时为对端记一条 PTS，读方总在位置推进时记一条 PTS。事务提交后才投递实时消息，规范回执通过已协商的连接或规范差量恢复。迁移 0119 在会话行保存已发位置，并以既有快照可见值回填。会话列表和按对端查询使用同一个持久化值。

独立网关和兼容网关共用规范已读事务。独立网关以已提交的账号 PTS 发布收件和已发回执。另一节点接收 Redis 事件时核对会话参与者及 PTS，再投递到该宿主下已完成同步的连接。

Rust 调用方通过 `AccountSession::messages_read_history` 提交已读位置并读取完整回执。账号会话使用当前 Wire2 的认证传输。

```rust
let receipt = account.messages_read_history(MessagesReadHistoryRequest {
    conversation: Some(conversation),
    max_conv_seq: 9_007_199_254_741_003,
    ..Default::default()
}).await?;
```

SDK 从已协商的实时包和账号差量处理两种 PLAIN 私聊已读更新，按账号 PTS 与同批消息交错应用。已缓存会话的收件位置、已发位置、未读数与账号游标同批提交。比如消息 A、读取 A、消息 B 依次到达，提交后 A 已读、B 仍计入未读。应用监听 `DialogUpdated` 获得已提交会话。尚未缓存的会话随正常快照读取。

Web 通过 `MessagingClient.markRead(conversation, maxConvSeq)` 从同一已认证实例提交规范私聊已读。位置用正十进制字符串，例如 `markRead("dm:11:30", "9007199254741003")`。回执包含十进制字符串 `pts` 与 `ptsCount`。临时断线返回 `NotConnected`，服务端确认后的会话状态通过既有同步入口更新。

Web 本地会话查询返回 BigInt 类型的 `top_message`、`read_inbox_max` 与 `read_outbox_max`。应用可将已展示的私聊位置通过 `.toString()` 传入 `markRead`。本地分页的 `limit`、`offset` 和 `next_offset` 为数字，下一页可直接使用返回的 `next_offset`。

Web 监听到 `dialog_updated` 后，可从解析过的 `payloadJson` 的 `positions` 读取上述三个位置。字段是十进制字符串。对端已读位置为 `9007199254741003` 时，JavaScript 解析后保留这个值。既有 `dialog` 字段继续提供会话摘要。

服务端确认 PTS 或 SEQ 已超出保留窗口，或者返回客户端位置高于服务端当前值（`SYNC_POSITION_AHEAD`）时，SDK 在同一事务中清除当前宿主、账号、设备的规范历史区间、会话快照和 SEQ 条目，保存重建代次及待取基线状态。随后执行 `getState`、`getDifference` 和首屏 `getDialogs`，完成首屏后允许读取历史。基线前断开或重启会重试 `getState`，基线保存后会继续补拉和首屏。旧代次的在途历史页无法写回。QTS 保留本地值，其他设备、频道和 E2EE 存储仍按原有范围管理。新授权触发 428 时，SDK 刷新握手基线后仍先尝试已保存位置，并以服务端返回的队列结果决定是否重建。

实时和差量的规范私聊消息在原有 PTS 批次中合并会话记录。快照返回前本地 PTS 前进时，丢弃旧页并重新请求，避免用未读历史不完整的实时记录覆盖服务器快照。置顶按 SEQ 覆盖，晚到的旧置顶条目不覆盖更新的快照。规范顶层信封保留在会话记录中，旧历史入口仍使用自己的消息 ID。

带 `MessageContent.noforwards` 的 PLAIN 文本沿用普通文本的实时和差量落库。规范原始信封保留该标记，应用读取 `SdkApi::get_envelope_history` 或 Web `getHistory` 时可据此显示转发状态。规范转发 RPC 与源消息鉴权由后续发送能力任务跟踪。

`messages.send` 也接收静态位置的 PLAIN 私聊信封。`MessageContent.kind` 使用 `Media`，媒体类型为 `LOCATION`，`geo` 使用带经纬度的 `GeoPoint`。经度范围为 −180 至 180，纬度范围为 −90 至 90，说明最多 1,024 个字符。客户端可在说明中使用现有消息实体。无坐标、无效坐标和不匹配的媒体字段返回 `ENVELOPE_INVALID`。位置消息沿用发送幂等、双方 PTS 与推送提交顺序。SDK 本地消息将其投影为 `MessageMediaGeo`，规范历史保留原始 `MediaContent`。

#### 独立 Web IM 附件绑定

文件宿主完成对象校验后，`messages.send` 可在 PLAIN 私聊或普通群的 `MediaContent` 引用该对象。例如，发送图片时设置 `type = PHOTO` 和 `file.file_id = <已确认对象的 UUID>`，沿用相同的 `random_id` 重试。服务端从存储确认记录填充大小、MIME 类型和文件名。对象必须在租户、宿主、发送者和目标会话内有效，未确认或已过暂存期限返回 404 `ATTACHMENT_NOT_AVAILABLE`。同一请求的重放继续返回已提交的原回执。

文件服务在签发访问凭据或返回字节前用 `envelope::attachment::read_attachment(conn, scope, id)` 查找已提交且可见的引用。它核对私聊参与资格，或普通群的当前名册权限与消息所在成员区间。暂存期限经过后，已提交引用仍按其消息授权读取。迁移 0146 约束对象的归属及消息关联。

独立网关配置私有 S3 后，在已认证的 without-updates 文件连接上提供 `file.upload` 和 `file.download`。代理上传目前上限为 256 KiB，使用 `bucket = "private"`，提供 `conversation`、逻辑上传键 `client_file_id`、文件名和字节。逻辑键应由调用方随机生成并在重试时保持不变。上传结果返回文件 UUID，客户端随后通过普通消息连接提交 `MediaContent.file.file_id`。同一逻辑键换用其他文件内容、名称或会话时返回 409。

例如，收件账号收到文件消息后，可发出 `FileDownloadRequest { file_id, bucket: Some("private"), range_start: Some(5), range_end: Some(11) }`。范围两端均包含，结果带实际范围、完整长度和由服务端识别的类型。两项同时省略时读取小文件全文。下载前会重新查询当前消息授权。上传响应提供 UUID，文件的私有 S3 路径与访问凭据留在服务端。 [共享 RPC 与对象存储示例](../../../crates/mp-im/tests/group_creation_postgres_contract/attachment.rs)

代理通道先登记上传意图，随后持同一暂存行的独占锁写入对象，核对实际长度和 SHA-256 后提交确认。对象已写入且确认事务未提交时，重试继续使用已有对象。上传重试键与对象 UUID 独立。回收后复用客户端上传键会生成新的对象 UUID，旧回执不能引用新对象。

启用文件存储的独立网关每 15 秒扫描已配置宿主。代理暂存 15 分钟后过期，后台等待 30 秒再尝试删除，留出时间让中断上传前已发出的请求完成。每个宿主一轮最多检查 16 个候选。回收持行锁重新检查消息引用，删除私有 S3 对象后才删除目录记录。S3 删除失败时目录保留供重试。已由消息引用的附件由会话保留策略管理。

部署使用预先创建的私有、未启用版本控制的桶，服务身份需要 `s3:DeleteObject`。从启用了附件的旧版本升级时，先排空旧网关，再应用尚未安装的附件迁移并启动新版本。 [上传确认迁移](../../../db/migrations/im/2026-12-03-000147_0147_im_attachment_upload_intent/up.sql) [附件回收迁移](../../../db/migrations/im/2026-12-03-000148_0148_im_attachment_expiry/up.sql)

### 独立文件分片

文件专用连接使用原有的 `file.multipartInit`、`file.multipartUploadPart`、`file.multipartComplete` 和 `file.multipartAbort`。独立宿主在初始化时要求目标会话、总长度和 SHA-256，返回 256 KiB 分片计划。单个代理对象最大 32 MiB。Wire2 的单消息上限低于 S3 的普通分片下限，代理分片暂存在 PostgreSQL，正式对象保存在私有 S3。

客户端保存 `file_id`、`upload_id` 和各片回执。断线后继续原上传句柄，重复提交相同字节取得同一回执。完成时校验全部分片回执和整文件摘要，在 S3 实际回读确认后返回正式引用。确认释放暂存字节并保留可重放的分片回执。取消释放暂存字节并锁定该上传句柄。过期目录删除时同时移除分片记录。

示例用两个 Auth 账号上传三个分片，替换上传连接后重试首片，再确认和发送附件。接收方经授权按范围下载并核对拼接后的 SHA-256。 [原生文件验收示例](../../../sdk/core/examples/group_operations_native.rs)

### 单对象预签名上传

显式设置 `IM_ATTACHMENT_S3_DIRECT_UPLOAD=true` 后，文件专用连接挂载 `file.presignedUpload` 和 `file.confirmUpload`。初始化提供目标会话、稳定客户端键、名称、长度和 SHA-256，单对象最大 32 MiB。签名默认有效 120 秒，最长 300 秒，且早于目录记录到期。客户端将原文件作为 PUT 请求体，遵循回执中的签名请求头。浏览器使用 Blob 或 File，由浏览器生成 Content-Length。

签名仅允许向作用域内的 `im-attachment-staging/` 键执行条件 PUT，绑定长度、类型、SHA-256 和禁止覆盖。提供 MD5 时一并绑定。提交确认时，网关核对调用者、暂存对象的实际字节和可选 ETag，再保存并回读正式对象，最后提交确认时间与内容类型。客户端凭正式文件 ID 发消息，收件人通过现有消息授权接口按范围读取。

启用直传的私有桶需要允许该 Web 应用源执行跨源 PUT，允许 Content-Type、If-None-Match、x-amz-checksum-sha256 及可选 Content-MD5，通过 ETag 确认时还需要暴露 ETag。网关按暂存到期回收直传对象，已引用的正式对象继续由消息保留策略管理。桶的生命周期规则仅匹配 `im-attachment-staging/` 前缀，用来清理极慢传输在网关回收后才完成的暂存对象。 [附件直传迁移](../../../db/migrations/im/2026-12-04-000150_0150_im_attachment_direct_upload/up.sql) [S3 条件写入](https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html) [S3 CORS](https://docs.aws.amazon.com/AmazonS3/latest/userguide/ManageCorsUsing.html) [S3 生命周期](https://docs.aws.amazon.com/AmazonS3/latest/userguide/lifecycle-configuration-examples.html)

### 分片预签名上传

同一直传开关也挂载 `file.presignedMultipartInit`、`file.presignedMultipartRefresh` 和 `file.confirmMultipart`。初始化提供目标会话、稳定客户端键、名称、长度和整文件 SHA-256。每片计划为 5 MiB，最后一片可更短，文件上限为 32 MiB。网关返回目录文件 ID、上传句柄和带签名的 PUT 地址。分片签名绑定暂存键、S3 上传 ID、分片编号和 Content-Length。浏览器可从 PUT 响应读取 ETag，通过 `file.presignedMultipartRefresh` 只续签剩余分片。 [S3 UploadPart](https://docs.aws.amazon.com/AmazonS3/latest/API/API_UploadPart.html)

完成请求提供各片编号和 ETag。网关合并 S3 分片后回读暂存对象，校验整文件摘要，并将验证后的字节写入正式对象。重试沿用原目录句柄。取消复用 `file.multipartAbort`。网关可按暂存键恢复初始化响应丢失的上传，并在到期后取消未完成的 S3 分片，清理暂存对象。启用此功能的存储身份需要按暂存前缀列出和取消分片上传。 [分片直传迁移](../../../db/migrations/im/2026-12-04-000158_0158_im_attachment_direct_multipart/up.sql) [S3 完成分片](https://docs.aws.amazon.com/AmazonS3/latest/API/API_CompleteMultipartUpload.html) [S3 取消分片](https://docs.aws.amazon.com/AmazonS3/latest/API/API_AbortMultipartUpload.html)

本地示例由受限 PostgreSQL 和 MinIO 合同驱动。测试先 PUT 第一片，再用同一上传 ID 续签第二片，校验错误 ETag 和越权拒绝，确认并发送附件后从收件侧跨分片边界读取。网页 SDK 源码复用这套合同，按工作区保留已确认分片。跨浏览器验收使用真实浏览器进行 PUT，文件 RPC 由原生 SDK 探针负责。打入新 WASM 后的应用内全链路验收继续在 Web IM 4.1 跟踪。 [分片直传验收入口](../../../web/apps/im/scripts/group-storage.integration.test.mjs) [浏览器 PUT 验收入口](../../../web/apps/im/scripts/native-attachment-transfer.integration.test.mjs)

F5 的客户端 `MessageObject` 校验只接受 `encryption_mode=0`。例如模式 1 返回 `VALIDATION_FAILED`。在规范 `messages.send` 中，只要批次含 `sealed` 信封或请求附带 `e2ee` 上下文，整个批次返回 `400 E2EE_CONVERSATION_NOT_ENCRYPTED`。客户端可用原 `random_id` 重新提交符合规则的明文批次。

```rust
let location = MessageContent {
    kind: Some(message_content::Kind::Media(MediaContent {
        r#type: MediaType::Location as i32,
        geo: Some(GeoPoint {
            kind: Some(geo_point::Kind::GeoPoint(GeoPointCtor {
                lat: 12.25,
                long: -54.5,
                ..Default::default()
            })),
        }),
        ..Default::default()
    })),
    ..Default::default()
};
```

首次会话快照提交后，`SdkApi::get_dialogs_page` 和 `SdkApi::get_dialog` 可在临时断线时从同一缓存授权读取已提交的私聊摘要。例如，`sdk.get_dialogs_page(0, 20, 0).await?` 会沿用本地排序和置顶。未提交的续页仍需等网络恢复后补齐。首次同步前断线，或者 PTS/SEQ 重建尚未提交首屏时，规范会话查询返回未就绪。返回前再次校验缓存授权和代次，避免读取过程中切换认证或重建时返回旧数据。

同一已认证 Wire2 连接在快照响应前收到更高 PTS 或 SEQ 的 PUSH 时，SDK 会重取落后的首屏或续页。即使 PUSH 还在等待本地入库，读者也只会收到通过位置校验的会话快照事件。

Web 的 `get_local_dialogs_page`、`get_local_dialog` 和 `get_local_dialog_by_id` 使用调用方 `MessagingClient` 已配置的 SDK API。不同宿主实例可分别读取各自的缓存，从同一 `SdkClient` 取得的副本共享原运行时。调用前需完成该实例的运行时配置。显式 `disconnect()` 会关闭该实例的本地入口，返回 `NotReady` 直到重新配置。

联合用例在本地启动实际 Wire2 WebSocket 网关，使用 PostgreSQL 中已登记的授权和两个 SDK 连接。发送方通过 SDK 的 RPC 传输调用 `messages.send`。收件方从 PTS `2147483657` 开始，在线消息由推送消费者交给 SDK，下一条在连接关闭后提交。SDK 用同一设备授权重开 SQLite，补拉后 PTS 为 `2147483659`，会话内保留两条消息和两条未读。重复补拉保持这个结果。此用例随严格 IM 合同套件运行。

```sh
cargo test --locked -p mp-server --features im --test im_send_atomic_postgres_test \
  should_apply_postgres_wire2_dm_push_and_offline_difference_in_the_sdk -- --test-threads=1
```

Wire2 连接异步记录设备状态。持久化事务从 `app_id` 查宿主绑定租户并校验认证租户，然后更新 IM 迁移创建的 `ab_im.admin_user_devices`。同一设备连接、断开、重连时，`capabilities.lifecycle_status` 依次为 `online`、`offline`、`online`。受限 `ab_im_app` 使用既有表写权限。设备状态的 `active` 和 `revoked` 仍使用 `status` 字段。

WebSocket 推送桥使用 `PushNotification.app_id` 选择宿主，缺省值沿用 `server.default_app_id`。例如账号 42 在两个宿主使用同一设备时，宿主 9 的 `PtsUpdate` 只广播到宿主 9 的该账号连接。设备定向事件还匹配设备号。各连接通过自己的推送闸门接收帧，同一宿主同一设备的合格连接共享一个可由 `messages.msgsAck` 确认的投递 ID。

兼容网关使用 `protocol::delivery_ack::DeliveryAckHost` 接入 `messages.msgsAck` 和 `messages.receivedQueue`。前者在认证连接的应用、账号和设备范围内解析 transport ID。后者先确认设备 QTS，再按原兼容约定确认 L1 投递。平台适配器使用原 Updates 仓储和默认应用配置。消息信封 v2 仍通过 `messages.received` 保存已应用的收件箱位置。

`updates::write::delivery_acks::DeviceDeliveryAcks` 接收宿主已解析的设备分区和 Updates 仓储。发送节点调用 `register_frame` 保存 transport ID 及其投递范围，任一接收节点可以调用 `confirm_frame` 结算。`confirm_seq` 处理旧版显式累计确认。结果同时返回当前游标、删除行数和游标是否推进，宿主据此更新指标。没有设备队列的兼容模式沿用本地映射，持久确认需要已配置的设备队列。 [独立接入示例](../../../crates/mp-im/tests/device_delivery_acks_contract.rs)

`SeqDrainer::confirm_delivery` 先保存确认游标，再从该设备的 L1 队列删除已确认的记录。例如，游标 2 已保存且清理失败时，重试同一 ACK 会删除第 1、2 条，保留第 3 条。重复确认已清理的范围会返回删除 0 条。

`SeqDeliverer` 在入队前按应用、账号和设备一次预留整批 L1 投递序号。`DeliverySeqCounter::advance_delivery_seq` 返回闭区间末尾，调用方用批次长度计算开始位置。内存、PostgreSQL、ScyllaDB 和 Redis 各自通过一次原子更新推进计数器。缓存写入和回退租约沿用同一个预留契约。 [并发示例](../../../crates/mp-server/tests/support/updates_store_parity_contract.rs)

多条 L1 更新共用一条推送事件。事件头携带第一条的投递位置，`seq` 是本批最后一个位置。兼容网关通过 `SeqDrainer::pending_delivery_batch` 从同设备队列读取已确认游标之后的完整批次。比如批次 8–10 已确认到 8，网关只发送 9 和 10，transport ID 对应位置 9–10。批次缺少任一待发位置时，本次派发不登记回执，未确认消息仍可按原队列恢复。Wire2 的账号 SEQ 字段使用 0。 [回执示例](../../../crates/mp-server/src/messaging/push_bridge.rs)

`SeqDrainer::confirm_delivery_range` 只删除当前帧覆盖的队列行。先确认位置 3–4 时，尚待发送的 1–2 保留，累计游标维持原值。收到与游标相接的回执后可以推进游标，重复确认也能再次尝试推进。历史 transport 映射缺少起点时，设备仍可补领保留的记录。明确传入累计位置的兼容确认入口保持原有契约。 [跨批次回归](../../../crates/mp-server/src/messaging/push_bridge.rs)

带回执的设备推送通过 `MessageServer::send_update_to_device_for_app_with_receipt` 发送。网关选定连接并编码帧后，先将 transport ID 和投递范围写入回执仓储，再写套接字。写入映射失败会停止派发，设备队列继续用于重放。首帧到达设备时，映射已写入配置的仓储。若套接字报错，映射沿用原有效期，已收到该帧的连接仍可确认。 [即时确认回归](../../../crates/mp-server/src/messaging/push_bridge.rs)

部署先应用 PostgreSQL IM 0135 迁移，升级所有处理该应用回执的兼容网关后恢复流量。ScyllaDB 在 Updates schema 初始化时为已有映射补充列。使用 `UPDATES_SCYLLA_INIT_SCHEMA=false` 的环境，在已预置的 Updates keyspace 执行 `ALTER TABLE delivery_msg_id_map ADD delivery_seq_start bigint` 后再启动网关。已有的回执映射按原有效期过期。

`mp_im::updates::cleanup::from_backend(&config, stores, metrics)` 按 Updates 配置装配保留扫描、任务协调和清理执行。兼容宿主传入原存储和可选的 `CleanupMetrics`。启用清理后，宿主可以通过协调器的 `spawn` 启动循环，通过返回的关闭通道停止。协调器收到持久化 `Running` 的错误时跳过该任务，并继续处理同批其他任务。仍为 `Pending` 的任务由下一轮扫描处理。

实时保留调度使用 `cleanup::scheduler::RetentionScheduler::new(&config, cleanup_store, now_unix_seconds)`。例如宿主提交设备 SEQ 3，配置最多保留 2 个位置，调用 `schedule_seq_overflow(device_partition, 3)` 会在该设备分片入队删除 SEQ 小于 2 的任务。重复提交共用同一任务 ID。宿主还可按已提交的 PTS、QTS、频道活动状态或 `differenceTooLong` 调度。兼容宿主用仓储的 `count_by_status` 刷新 0 号分片待处理数。 [调度接口与示例](../../../crates/mp-im/src/updates/cleanup/scheduler.rs)

清理仓储按任务 ID、分片、创建时间和重试次数条件领取。比如两个网关同时读到重试次数为 0 的同一任务，只有一个能写入 `Running`。重复入队保留原状态。若执行失败，`requeue_failed` 仅更新匹配的失败尝试，持久化增加后的重试次数并清除上次的运行字段。

ScyllaDB 将清理任务存在按 ID 分区的 `cleanup_tasks_by_id`。领取、重入队和终态写入使用同一行的 CQL 轻量事务，扫描通过状态索引查找候选项。部署时先停旧版清理写入，随后由 Updates 的 schema 初始化按状态分页回填 `cleanup_tasks`。初始化在完成整表回填后标记新存储就绪。回填使用条件插入，旧表保留用于核对。已归档的导入任务保留 ID，以便回填重跑时继续去重。关闭 `UPDATES_SCYLLA_INIT_SCHEMA` 的部署通过同一初始化流程预置并完成回填后再启动清理。

## 6. 内容审核钩子

```rust
#[async_trait] pub trait ModerationHook: Send + Sync {
    async fn check(&self, tenant_id: Uuid, miniapp_id: Uuid, direction: Direction, content: &ImContent) -> ModerationVerdict;
}
pub enum ModerationVerdict { Allow, Block { reason: String }, Review }
```

默认实现：关键词表（`platform_settings.im_blocklist` + 租户覆盖）+ URL 域名必须在小程序 `allowed_domains.request`；`Block` → `InvalidParams{reason:"moderation_blocked"}`；`Review` → 消息入 [搬: `admin_moderation.rs`] 审核队列，投递暂缓。用户举报 → [搬: `admin_reports.rs`] 运营处理；运营封禁会话 → 关闭会话 + 审计。

## 7. 部署与运行

- `MP_ROLE=im` 实例监听 `PROTOCOL_SERVER_PORT=8081`（WSS wire2）；http 面的 `/v1/open/im/*` 在 `auth` 角色上（`/v1/open` 随 auth 角色部署，`mp-server.md` §4），通过节点总线（NATS 或 Redis pub/sub，[搬: `cluster/`]）把消息路由到持有连接的 im 实例。
- 协议存储：`PROTOCOL_STORAGE_BACKEND=postgres`（`ab_im` schema，RLS 由 `ab_im_rls` 迁移提供）。
- 推送凭据（APNs key、FCM service account、Harmony）按宿主 App 配置：`mp_identity.push_credential(host_app_id, provider, credential_enc)`，经 `tenant.host_apps.push_credentials.put/delete` 配置（属主 `mp-identity.md` §11）。
- wire2 版本：`wire_major` 当前与上一主版并存 18 个月（api-conventions §8）。

协议设备记录与握手状态的内存和 PostgreSQL 后端由 `mp-im::protocol::storage` 提供。已有宿主可继续使用 `mp_server::messaging::protocol_storage`。新宿主启用 `mp-im/postgres` 后可直接打开已迁移的存储。连接池将查询固定在 `ab_im`，启动只需读取已迁移表的权限。

```rust
use mp_im::protocol::storage::{open_migrated_postgres, SharedServerStorage};

let storage = SharedServerStorage::new(open_migrated_postgres(&database_url)?);
```

宿主可用 `mp_im::protocol::id_allocator::ProtocolIdAllocator` 分配应用内协议 ID。PostgreSQL 使用 `from_postgres` 注入连接池，ScyllaDB 使用 `from_scylla` 注入已选定 keyspace 的会话。已迁移的 PostgreSQL 使用 `ab_im.protocol_id_allocators`，应用计数器随数据库持久化。

```rust
use mp_im::protocol::id_allocator::ProtocolIdAllocator;

let allocator = ProtocolIdAllocator::from_postgres(im_pool);
let protocol_user_id = allocator.allocate_user_id(app_id).await?;
```

启用平台 Wire2 凭据的 `im` 角色在启动时从 PostgreSQL 获取授权池。选择 `DATABASE_BACKEND=scylla` 时，端点仓储使用 ScyllaDB，平台设备授权从 `DATABASE_URL` 打开同一角色的 PostgreSQL 池。该地址先经过迁移及服务角色检查。平台 Wire2、宿主推送凭据、审计与 PostgreSQL 就绪探针共用该池。OAuth 凭据签发由接入 PostgreSQL 的 Auth 角色负责。

在此组合中，协商为信封 V2 的连接使用授权池读取会话快照，提交私聊和确认收件箱。同步水位与 Wire2 恢复也使用该池。旧协议的会话列表继续由 ScyllaDB 仓储提供。

V2 私聊使用同一 PostgreSQL 池处理历史分页、按用户或 `conv_…` 通知引用查会话，以及提交已读水位。旧历史坐标和群组或频道会话选择器仍由兼容仓储处理。 [双 SDK 验证](../../bugfix/BugFix-20261201-im-scylla-envelope-reads.md)

平台 P2P 的证书、对等端、邮箱和通话状态也通过该 PostgreSQL 池读写。各兼容网关从同一数据库读取证书吊销事件，并用 PostgreSQL 的宿主映射解析通话清理范围。拆分部署时，邮箱过期及证书吊销扫描由连接同一数据库的 `MP_ROLE=worker`、`DATABASE_BACKEND=diesel` 进程执行。

IM 的凭据查找调用 `mp_im.read_host_push_credential(tenant_id, app_id, provider)`。例如宿主 740 的 APNs 查找先进入宿主所属租户事务，再使用该宿主的协议映射读取密文和版本。宿主或租户暂停时，函数只返回停用状态。未设置租户、跨租户或无对应宿主映射时返回零行。`ab_im_app` 的访问权限限于该函数。

PostgreSQL 端点实体及仓储位于 `mp-im`。`PostgresDeviceTokenEndpoints` 接收 IM 连接池，提供按所有者查询、设备令牌轮换、解绑、密钥版本保护和 outbox 租约。轮换与解绑使用当前租户的端点版本，并在同一事务记录失效事件。平台仓储适配器继续提供原有方法及错误类型。

`mp-im/push-tokens` 提供两条 Wire2 设备令牌 RPC、AES-256-GCM 封装和 Vault KV v2 密钥读取。独立网关与兼容网关使用相同的请求校验、端点版本规则、密文格式和 RPC 回执。独立入口注入受限 PostgreSQL 连接池与平台授权复核，兼容入口通过仓储适配器接入 PostgreSQL 或 ScyllaDB。

```rust
use mp_im::push::postgres_endpoints::PostgresDeviceTokenEndpoints;

let store = PostgresDeviceTokenEndpoints::new(im_pool);
let endpoints = store.list_for_owner(&verified_owner_scope).await?;
```

启用 `mp-im/scylla-backend` 后，可以将已经选择 keyspace 的 ScyllaDB 会话注入同样的端点能力。以下查询使用已验证的租户、应用、账号与设备范围。

```rust,ignore
use mp_im::push::scylla_endpoints::ScyllaDeviceTokenEndpoints;

let store = ScyllaDeviceTokenEndpoints::new(scylla_session);
let endpoints = store.list_for_owner(&verified_owner_scope).await?;
```

同时启用 `push-tokens` 可将该实现直接交给登记服务及 outbox 派发器。设备槽位与密钥引用移除的 CQL 随 `mp-im` 发布。兼容宿主应用两个 crate 的迁移，保留原仓储入口和错误映射。

宿主完成认证后，可用 `account.registerDevice` 提交 `token_type=2`、FCM 令牌及 `use_verified_device_owners=true`。服务端返回 `endpoint_version`。解绑单个令牌时提交该版本和同一令牌。退出当前设备时只提交 `unregister_current_device=true`，网关按账号和设备清理其关系。 [Vault 部署配置](../ops/deployment.md#独立-im-网关)

PostgreSQL 原生换绑入口按租户、宿主、设备、令牌类型和沙箱环境串行。新端点登记、旧端点的该设备关系移除和失效 outbox 记录在同一租户事务提交。旧令牌仍属于另一设备时保留该关系。再次使用已删除的物理令牌时，从既有失效记录继续递增版本。迁移 0123 用复合索引查找该设备的历史端点。

Wire2 的 `account.registerDevice` 和 `account.unregisterDevice` 使用连接中已经验证的租户、宿主、账号与设备。PostgreSQL 的 `mp_im.read_device_push_owners`（迁移 0124）和 ScyllaDB 的活跃设备会话索引在当前授权有效时提供同设备账号集合。常规请求的 `other_uids` 必须与服务端结果一致，按令牌解绑须携带登记返回的 `endpoint_version`。

如果 Wire2 使用平台 IM 凭据，设备令牌 RPC 会复核当前通道的授权。应用 OAuth 路径同时复核当前访问令牌和换凭据时验证的设备会话。同一 Noise 通道换发凭据后，复核使用新授权引用，登记和解绑的范围仍是原租户、宿主、账号和设备。平台路径只签发当前账号的设备令牌归属证明。端点版本及仓储提交规则与其他 Wire2 会话共用。

宿主可用 `use_verified_device_owners=true` 登记，并将 `other_uids` 留空。服务端生成账号集合，仅在已有端点全部属于同一设备时读取现有版本并使用 CAS 更新。同一令牌可在新账号登录后更新账号集合。退出时发送仅含 `unregister_current_device=true` 的请求。服务端逐一使用当前端点版本移除该账号在当前设备的绑定；同设备的其他账号、其他设备及其他应用的关系均保留。遇到版本冲突后，调用方可重试并重新读取当前绑定。公开路由由 RPC 清单中的数据库及 SDK 验收门禁控制。

生成 RPC 清单时，PostgreSQL、ScyllaDB、原生 SDK 和 WASM 的设备令牌验收全部通过后，`device_token_handlers` 同时获得两个方法的注册权。网关用当前后端的原生仓储，并与推送投递共用 Vault 密钥配置。密钥不可用时，登记返回可重试的 `503 DEVICE_TOKEN_KEY_UNAVAILABLE`，保留既有端点。解绑依照已验证的所有者和端点版本执行，可以在密钥故障期间完成。

共享端点登记后，在返回成功前再次读取活跃账号。若另一个账号已撤销授权，服务端按版本移除该账号的关系，并返回清理后的端点版本。

IM 的退出处理器撤销当前会话时，先提交授权撤销与会话 outbox，再按认证范围清理该账号在当前设备上的推送关系。PostgreSQL 的令牌认证、退出及 outbox 均使用 `public` 中的身份表，即使连接优先搜索 `ab_im`，也与设备归属查询使用同一份授权状态。换绑在授权撤销前完成时，退出仍可移除换绑后出现的关系。内联清理失败时返回服务不可用，已提交的授权撤销仍然生效。

会话 outbox 派发器重放 `self_logout` 的设备退出意图时，先补做端点清理，再确认事件。每个端点使用原版本执行 CAS，并查询租户、应用、账号和设备的当前授权。账号已在同一设备重新登录时，保留当前推送关系。清理失败时，设备退出事件遵循原有持久化退避重试，精确授权会话的撤销事件可独立投递。

端点 outbox 派发器在确认登记或所有者变更事件前，按端点版本复查所有者的活跃授权。即使退出事件已经完成，旧账号集合在其后写入且登记进程中断，端点事件仍可清理已退出账号。PostgreSQL 仅在认领与确认 outbox 的事务内切换到 `ab_im_worker`，端点写操作继续按租户设定范围。本地事件总线在清理后确认。共享总线不可用时可补做清理，失效事件保留到可投递为止。

平台凭据网关通过 PostgreSQL 的 `mp_im.has_active_platform_push_owner` 复查登记事件（迁移 0133）。该过程只返回当前租户、协议应用、账号和设备的活跃状态，沿用平台设备会话校验并考虑 IM scope 停用。宿主绑定有效时，应用 OAuth 令牌续期不会清理推送端点。宿主绑定撤销后，待处理登记事件会按端点版本移除失效归属。端点的读写和事件确认仍由网关选用的仓储执行。

兼容和独立网关共用 `mp-im::push::endpoint_outbox` 的租约处理、授权复查和确认逻辑。独立网关按 `MP_WIRE2_ENVELOPE_V2_HOSTS` 中的租户和应用领取事件。默认模式在本地完成确认，每秒扫描一次，可通过 `DEVICE_TOKEN_ENDPOINT_OUTBOX_POLL_INTERVAL_MS` 配置。使用共享 broker 的环境由 broker 派发器发布事件并等待回执。

独立网关为本机提交的消息开启首次离线推送和已配置的重试。端点 outbox 改由共享 broker 结算时，Redis 投递与本机首次外推仍处理这些消息。 [本机合同](../../bugfix/BugFix-20261202-standalone-im-offline-broker.md)

#### Web Push 传输和设备订阅

`mp_im::push::web_push` 接受符合 `PushSubscription` 的 HTTPS 端点、P-256 接收公钥和认证密钥。`WebPushTransport` 使用配置的精确 HTTPS 来源、VAPID ES256 和 `aes128gcm` 记录发送，消息 TTL 为 60 秒。供应商回复 404 或 410 时可按该次订阅版本停用，429、408、网络错误及 5xx 可重试。重定向不跟随。 [传输实现](../../../crates/mp-im/src/push/web_push.rs)

`WebPushSubscriptionCipher` 使用应用服务器持有的 256 位存储密钥。AES-GCM 的关联数据包含租户、应用、账号、设备、Auth 会话和版本。`ab_im.bind_web_push_subscription` 用精确设备会话验证登记，以前一版本控制并发修改。发生浏览器复登时，较新的 Auth 会话可以凭准确的前一版本，在同一租户、应用、账号和 Web 设备内转移订阅。转移后的密文使用新会话和版本，供应商迟到响应按旧版本结算。`ab_im.active_web_push_subscriptions` 只返回授权仍有效的已启用订阅。`ab_im.retire_web_push_subscription` 可按原版本将密文置空。网关应为每次投递尝试重新读取授权订阅。 [订阅仓储迁移](../../../db/migrations/im/2026-12-04-000155_0155_im_web_push_subscriptions/up.sql) [复登迁移](../../../db/migrations/im/2026-12-04-000157_0157_im_web_push_reopen/up.sql)

独立网关的 `POST /api/v1/web-push/subscription` 通过同源身份宿主接受查询、启用和停用。它按现有 `Device` 凭据查找当前会话，限定已在网关配置的宿主和 Web 设备，使用网关配置的 HTTPS 推送服务来源，并把应用引用与账号等授权作用域分开处理。 [接口与配置](../../../web/apps/im/docs/auth-host-api.md#web-push-订阅)

显式退订原子核对订阅版本和会话所有者。浏览器复登后，较新的 Auth 会话可凭原版本停用同一租户、应用、账号和 Web 设备的订阅，并可重放同一版本的退订。更新将订阅密文置空，保留原版本，并把停用记录归入当前会话。先前会话无法凭原版本重新登记。浏览器按应用、账号和设备密钥保存待退订版本，收到回执后释放原 PushManager 订阅。 [网关实现](../../../crates/mp-im/src/push/web_push/http.rs)

网关从已提交的账号 PTS 读取最近五分钟内未读且未撤回的私聊消息，通过跨节点的完整在线视图筛选离线设备。密文负载只包含 `sessionRef`、网页会话地址 `conversationLink`、十进制 `sequence` 和订阅 `version`。暂时失败以 PTS 与订阅版本写入已有外推重试表，具备浏览器推送配置的独立网关按租约接管。重试重新核对未读状态、在线状态、Auth 会话和订阅版本。404 或 410 只清除该次投递的旧版本。

在已应用 `core,im` 迁移的空验收数据库运行订阅合同。脚本会切换到 `ab_im_app` 并在结束时回滚测试数据。

```sh
psql -X "$TEST_DATABASE_URL" -f scripts/migrate/fixtures/web-push-subscription-scope.sql
cargo test -p mp-im --features gateway-bin --lib push::web_push
```

#### 原生供应商与端点事件

PostgreSQL 端点登记及重新加密以微秒精度写入时间戳。仓储提交的端点、关联 outbox 和返回的时钟值使用同一精度。重新加密保留原始创建时间。 [仓储回读合同](../../../crates/mp-server/tests/device_token_endpoint_repository_postgres_contract_test.rs)

兼容网关从 `DeviceTokenEndpointOutboxDispatcher::spawn_managed` 取得共享任务句柄。停机先停止轮询，再等待正在执行的批次完成派发及租约确认或失败重排。取消停机等待后，可用同一句柄继续等待。

PostgreSQL IM 节点的首次外推与重试共用 `PostgresCredentialSource`。每次交付先读取已提交版本，按宿主、通道、版本和协议环境缓存 APNs 或 FCM 实例五分钟。版本 2 替换版本 1 后，下一次交付立即用版本 2。删除或停用使宿主进入无凭据状态。历史映射可使用进程级通道配置。

例如已配置凭据的宿主收到新消息提醒，供应商请求只带固定通知标题、`type=im` 及已提供的 `session_ref`、`unread` 路由字段。调用前剔除消息预览、发件人、会话名称与其他自定义字段。APNs 主机选择使用发送范围对应的环境，已登记端点采用其沙箱标志。

HarmonyOS NEXT/5.x 使用 Push Kit v3。`token_type=13` 选择 Harmony，设备登记时 `app_sandbox=false` 且 `secret` 为空。服务端从宿主凭据取得 RSA 服务账号，签发有效期一小时的 PS256 JWT，到期前五分钟刷新。Push Kit 返回 401 或拒绝 JWT 时重新签发一次，设备令牌业务码 `80300007` 进入既有端点失效清理。 [华为签名规范](https://developer.huawei.com/consumer/en/doc/harmonyos-guides/push-jwt-token/) · [华为通知请求](https://developer.huawei.com/consumer/en/doc/harmonyos-guides/push-send-alert/) · [华为响应码](https://developer.huawei.com/consumer/en/doc/harmonyos-references/push-scenariozed-api-response/) · [协议推送令牌类型](https://core.telegram.org/api/push-updates)

单实例、Redis 集群和 NATS 集群在可见消息外推前按宿主和账号查询可接收实时更新的设备。若设备 A 在线且 B 离线，定向到 A、B 或向账号广播时，A 收到 WebSocket 更新，外推只使用 B 的已登记端点。Redis 集群从共享注册表获取可能持有连接的节点，每个节点从本机在线连接表返回设备集合。例如 A 在线于节点 11，发送发生在节点 10，节点 10 收到节点 11 的响应后排除 A。共享注册表不可读或一秒内有节点未答复时，本次外推跳过，WebSocket 投递和离线补差仍可用。

以 `UPDATES_EVENT_BUS_BACKEND=nats` 选择 IM 更新总线，投递按实际连上的适配器执行。广播订阅直接投递各节点的本机连接。`EVENT_BUS_NODE_CONSUMER_GROUP` 配置为共享组时，由收到原事件的节点通过 Redis 只给同组节点补发，独立消费组收到自己的 NATS 事件。NATS 外推在确认设备离线后，按租户、应用、收件人、消息事件和物理推送端点在 Redis 原子领取首次供应商调用。领取记录保留七天，组间广播和该窗口内的消息重投共用同一记录。共享在线视图或领取不可用时跳过本次外推，消息仍可用 PTS 补差。

接入自有 broker 时，生产者可使用 `event_partition(&event)` 保持原分区键。消费者为消息实现 `BrokerDelivery`，把订阅流和接收指标回调传给 `poll_pending_broker_batch(&mut stream, limit, observe)`。将返回的批次传入 `process_pending_batch(batch, retries, apply, save_dead_letter)`，再调用结果的 `acknowledge().await`。执行器按分区次序应用事件，成功处理或保存死信的投递按原到达顺序逐条确认。原始读取仍可使用返回前确认的 `poll_broker_batch`。`stream_ended=true` 时以原主题和消费组重新订阅，100 毫秒空闲超时保留订阅。 [真实 JetStream 示例](../../../crates/mp-server/tests/updates_shared_mq_two_node_test.rs)

使用原生 PostgreSQL 且计数器跟随存储时，可从同一 `UpdatesStorage` 取得 `postgres_fixed_writes()`，将该后端借给 `WriteEventApplier::with_postgres_fixed_writes`。例如账号 PTS 7 的日志写入出错时，事务回滚 PTS 7 和该事件的去重领取。解除故障后用同一事件 ID 重投，日志与 PTS 7 共同提交。设备 QTS 与频道 PTS 采用相同边界。 [兼容宿主示例](../../../crates/mp-server/src/updates/manager.rs)

普通 PLAIN V2 私聊使用迁移 0122 保存的会话 UUID，按 `conv_` 加 26 位 Crockford Base32 编码，通过 `session_ref` 下发。外推从已提交的接收方 PTS 读取当前会话未读数。在租户和宿主内从令牌所有者索引查找已登记设备。静默消息、发给自己的消息及已读消息不会触发外推。供应商自定义数据例如 `{"type":"im","session_ref":"conv_01K99YKXYVF3ER0CQ2VP4SH0ZZ","unread":"2"}`。客服和通知会话继续使用 §3 的 `mp_ses_` 规则。

宿主点击普通私聊通知后先恢复已认证的 Wire2 主连接并完成 `updates.getState`。再调用 `messages.getPeerDialogs`，请求只带字段 10 的 `session_ref`。兼容和独立网关共用引用解析和可见快照检查，在同一个租户事务中验证当前应用和账号对私聊的可见性，并返回一个包含历史位置的 `DialogItem`。未知引用与无权访问的引用均返回空列表。格式错误或同时指定 `peers` 返回 400。

Rust SDK 可用 `AccountSession::resolve_push_dialog` 把通知引用转为当前宿主的 `DialogId`。拿到会话坐标后，宿主可打开现有聊天页并按正常会话历史流程补齐消息。

```rust
let dialog = account.resolve_push_dialog(&notification.session_ref).await?;
if let Some(dialog_id) = dialog {
    host.open_dialog(dialog_id).await?;
}
```

若供应商首次响应 503，重试任务保存接收方的 64 位账号 PTS 作为事件标识。重试重新读取持久会话和已读位置。例如一批两条消息首次外推时未读数为 2，重试前读掉第一条后只外推第二条，未读数为 1，会话引用保持相同。消息正文不会进入供应商载荷或重试任务。

独立网关对同一条消息最多并行派发 4 个已核验的离线端点，每个网关进程的首次派发上限为 16 路。慢端点等待供应商时，同批其他端点可以完成。各端点的结果独立处理，暂时失败按端点版本写入重试队列。

宿主推送凭据查询遇到数据库连接池超时、查询失败或查询任务失败时，首次派发与重试均按暂时故障处理。恢复后重新读取宿主映射及当前凭据版本。宿主映射缺失、配置缺失、凭据格式错误和 KMS 解包失败仍按配置不可用处理。诊断仅记录失败阶段。

PostgreSQL 推送失败记录的主键与逻辑范围均有唯一约束。写入在已绑定租户的事务内按失败记录键串行，避免同一记录的并发写入落到另一个唯一索引后报冲突。不同记录独立写入。

重试发送前使用与首次投递相同的设备在线查询。若设备 1002 在首次 503 后连上另一 Redis 节点，任务以 `device_online` 结束。在线视图不可确认时，本轮按原有指数退避处理，默认最多三轮。在线复核不影响已提交消息的实时投递或补差。

供应商拒绝凭据后，首次投递和重试均记录 `terminal:credential_rejected`，保留设备令牌及宿主凭据。例如 APNs 拒绝签名时，`mp_im_push_credential_invalid_total{provider="apns"}` 加 1。FCM 的 404 仅在明确返回 `UNREGISTERED` 时清理令牌。Harmony 在 JWT 刷新后仍被拒时计入同一指标。终态和指标仅记录分类，不传递供应商正文。 [Apple APNs 响应](https://developer.apple.com/documentation/usernotifications/handling-notification-responses-from-apns) · [FCM v1 错误码](https://firebase.google.com/docs/cloud-messaging/error-codes) · [华为 Push Kit 响应](https://developer.huawei.com/consumer/en/doc/harmonyos-references-V5/push-scenariozed-api-response-V5/)

独立网关在服务监听地址的 `GET /metrics` 输出进程级 Prometheus 计数，三个供应商的初始值均为零。Prometheus 直接采集网关服务端口，公开 Wire2 Ingress 保持原有路径。

迁移 0121 提供 `mp_im.enqueue_host_push_credential_alert(tenant_id, app_id, host_app_id, provider, revision)`。首次推送和重试收到凭据拒绝时，使用发送前选定的宿主和版本调用它。若宿主 740 的 APNs 凭据版本 2 被拒，每位已分配的活跃管理员在 `mp_notify.inbox_item` 最多得到一条版本 2 的通知，参数仅含 `host_ref`、`provider` 和 `revision`。过期版本的响应返回零行。写入故障记录告警，推送保留供应商拒绝终态。收件人可通过租户控制台站内信读取和标记已读，接口与数据库角色见 [mp-notify §7](mp-notify.md#7-站内通知)。

首次投递遇到 503 等暂时故障时，消费者按宿主租户写入待重试记录。默认等 60 秒执行第一次重试，后续分别等 120 和 240 秒。第三次仍暂时失败时立即记终态。重放同一消息和设备端点只保留原记录，已认领或已结束的任务保持原状态。原生端点重试时仍核对原端点版本。PostgreSQL 写入可用 `ab_im_app`，全局轮询使用具备 `ab_im_worker` 权限的连接。`EXTERNAL_PUSH_RETRY_WORKER_ENABLED` 默认有效，已有关闭配置可暂停消费。

使用默认 Redis 部署的独立网关只读取 `MP_WIRE2_ENVELOPE_V2_HOSTS` 内的规范私聊任务。PostgreSQL 在限制批次大小前筛选租户、宿主和消息类型。网关启动后立即认领到期或租约已过期的任务，同一条记录以尝试次数校验结果。例如节点在第 1 次尝试中退出，另一节点可在租约到期后认领第 2 次尝试，第 1 次的迟到结果无法改写它。独立网关每次持有 60 秒租约，调用链最长运行 45 秒。重试复核未读消息、端点版本、在线视图和设备授权。Redis 在线视图不完整时按退避重查。

独立网关在提交普通私聊时，将接收方的租户、应用、账号和 PTS 写入 `ab_im.im_offline_push_intents`。提交后唤醒派发，定时扫描也会认领到期的行。多个节点以租户事务、行锁和 60 秒租约认领，只有仍持有原租约的节点能删除任务或延后再试。已读、已在线及没有有效目标的消息在重新核对后结算。已开始的供应商暂时失败继续使用独立重试队列。

IM 迁移 0191 为首次派发任务保存已结算的端点。每个端点完成首次发送、终态写回、无效令牌清理或持久重试入队后，网关以当前租约记录设备号、端点范围摘要和版本。其他端点失败时，下一次认领重查未读、权限和在线状态，跳过已经结算的端点版本。旧任务自动获得空列表。

正常停机排空已认领的工作，未认领的任务留给下一进程。进程在供应商接受请求和数据库记录结算之间退出时，接管节点仍可能重复投递该端点的通知。

PostgreSQL IM 部署先应用 `im` 迁移，再启动连接数据库的 Updates 运行时。运行时要求 `search_path` 将 Updates 表解析到 `ab_im`，并校验迁移安装的表。服务登录继承 `ab_im_app`，仅在重试扫描、认领和状态更新的事务内切换到 `ab_im_worker`。例如以下 PostgreSQL 17 命令使用 `im_service_login` 表示实际服务登录。

```sql
GRANT ab_im_app TO im_service_login;
GRANT ab_im_worker TO im_service_login WITH INHERIT FALSE, SET TRUE;
ALTER ROLE im_service_login SET search_path = ab_im, public;
```

集群节点默认每 30 秒更新心跳。连续缺少心跳满 90 秒时进入 `Suspect`，原有分片归属在观察期保留。满 150 秒时进入 `Dead` 并按现有最少负载策略将分片交给活跃节点。测试以可推进的单调时钟验证心跳和状态转换。

编译 `redis-cache` 的 IM 集群默认使用 Redis 注册表。节点和分片分别使用逻辑键 `mp:im:cluster:nodes` 和 `mp:im:cluster:shards`，由平台 `REDIS_KEY_PREFIX` 映射到部署空间。例如 `REDIS_KEY_PREFIX=mp:staging:` 映射为 `mp:staging:im:cluster:nodes` 和 `mp:staging:im:cluster:shards`。需要使用进程内注册表时可设置 `CLUSTER_REGISTRY_BACKEND=inmemory`。显式设置 `CLUSTER_REDIS_PREFIX` 的部署继续用该物理前缀。

Redis 暂时不可用时，节点仍可读本机注册视图。外推取得共享成员视图后才能判断设备离线。例如 IM 节点先于 Redis 启动，随后 Redis 恢复连接，节点在后续心跳补登记并读取原有共享分片。只有空的共享分片哈希会由首个登记者初始化。

Redis 跨节点推送频道使用逻辑地址 `mp:im:cluster:push`。例如节点 10 提交 PTS 21 后，现有事件消费者在本机投递并异步转发同一通知。节点 11 收到后按宿主、账号和设备选择在线连接。节点 10 跳过自己的 Redis 通知。Redis 断开时本地投递继续，接收任务会重新订阅，丢失的通知由持久差量补齐。协议节点停机时释放订阅。

独立网关的 `messages.setTyping` 支持私聊。认证用户提交 `InputPeerUser{user_id}` 和输入动作，同宿主在线对端收到 `UpdateUserTyping`。两种宿主共用输入状态构造和实时通知格式。独立网关用独立有界队列和 Redis Pub/Sub 投递，输入状态的账号 SEQ 为零。当前应用以认证上下文为准。指定其他应用返回 403，应用范围内不可见的对端返回 404。 [WSS 调用示例](../../../crates/mp-server/tests/im_platform_device_id_postgres_test/standalone_delivery.rs)

兼容网关调用 `mp_im::protocol::typing::legacy::handle_set_typing` 处理私聊、群聊和频道输入状态。宿主传入群聊和频道成员查询及实时发布适配器。成员页带原始扫描数，以便跳过无合格接收方的页并继续查找。基座过滤发送者、去重接收方并保留频道话题坐标。该 RPC 沿用同步方法和 5 秒时限。 [独立调用示例](../../../crates/mp-im/tests/legacy_typing_contract.rs)

每个接收账号产生一条 `RealtimeAccount` 通知。兼容网关在接收总线事件时按已认证的应用和账号选择本机正常连接，排除请求来源设备，并按设备去重。例如目标应用的设备 11、12 在线且请求来自 12 时，仅设备 11 收到输入状态。同账号在其他应用的设备不参与投递。通知的 PTS、QTS 和 SEQ 为零。 [总线联调](../../../crates/mp-server/tests/updates_shared_mq_two_node_test.rs)

健康检查只有在对应节点记录仍与读取时一致的情况下才更新状态和报告变更。心跳和显式状态更新也按单节点比较后写入，冲突时重新读取。查询节点所持分片时从共享分片映射生成结果，分片变更只更新分片键。例如分片 2 从节点 10 转给节点 20 后，两个实例的节点查询均按新映射返回分片 2 的归属。

`initConnection` 从已认证的 RPC 上下文取得租户、应用、用户与设备标识。独立与兼容宿主共用 `protocol::device_profile_postgres::PostgresDeviceProfileStore`。它在租户事务中访问 `ab_im.device_profile_records`。原生 `INSERT … RETURNING` 返回本次写入的设备资料和版本。冲突更新保留 `created_at`，推进 `last_seen_at` 和 `version`。兼容宿主也可通过原有 ScyllaDB 仓储接入相同资料模型。

消息信封 v2 的 `begin_envelope_sync` 使用已认证授权范围读取账号 `pts`、`seq` 和设备 `acked_qts`，并在同一租户事务建立首次同步基线。`pts` 按现有宿主与账号分区从 `pts_counters` 读取。设备已确认 `qts=17`，队列最新位置是 `qts=24` 时，首次同步给出 17，客户端从该位置继续补齐。新设备的确认位置为 0，账号的 `pts` 和 `seq` 按同一宿主和用户共享。相同授权会话换连接后沿用既有基线。

`UpdatesGetStateResponse` 的 `result` 使用字段 1。已认证且协商信封 v2 的连接还会收到字段 2 `sync_state`，其中 `seq` 可以表达 `4294967324` 等 64 位账号位置。处理器在发送前通过 IM PostgreSQL 池读取这三个位置并建立授权基线，存储不可用时返回 `503 IM_ENVELOPE_SYNC_UNAVAILABLE`。

具备授权范围的主连接在成功入队含 `sync_state` 的 `updates.getState` 响应后，用其中的 `qts` 初始化本连接的已投递位置。后续收件箱页只推进该位置。重试 `getState` 沿用当前连接的已投递位置。

RPC 处理器通过 `RpcContext::delivered_inbox_qts` 读取当前主连接的已投递位置。同设备未完成同步的另一条连接从 `None` 起步。这个位置为收件箱续拉和确认提供连接范围的依据。

`UpdateQts` 通过 `send_update_to_device_for_app_with_msg_id` 投递。服务端校验条目位置，选择与宿主、账号和目标设备匹配且已打开同步闸门的 v2 连接。比如设备 A 成功收到 QTS 18，A 的该连接可以确认 18。同账号设备 B 继续使用自己的队列和已投递位置。线路发送失败时保留该连接原位置。账号级广播拒绝设备 QTS 包。

`messages.getInbox` 在已协商 v2 的主连接完成首次同步后分页读取当前设备队列。请求 `after_qts=17, limit=1` 时，若首条位置为 18、队列头为 24，响应会给出 `covered_qts=18`、`head_qts=24` 和 `has_more=true`。成功入队的页推进该连接的已投递位置。同步前返回 428。游标超过队列头返回 400 `SYNC_POSITION_AHEAD`，`details` 使用与差量相同的 `queue=qts` 和十进制字符串 `client`、`server`，位置取自认证设备的查询范围。

`messages.ackInbox` 在同一设备事务内确认 `max_qts`。连接只收到 `qts=17` 时，确认 18 返回 400 `QTS_ACK_BEYOND_DELIVERED`。收件箱页把本连接的位置推进到 18 后，同一确认可以删除已处理的条目。重复确认返回 `acked=0`。

SDK 按认证宿主、账号和设备保存本地已应用 QTS 及服务端确认 QTS。旧范围在首次收到未确认位置前沿用原游标作为确认基线。比如服务端确认 17，下一片覆盖 21，设备把消息、可安全跳过的开放设备更新和应用位置 21 同批保存。首次或重连差量仍从确认位置 17 请求。同轮尚有续页时使用上一片覆盖位置 21，避免首轮确认闸门下重复同一片。回放不会降低本地应用位置。

SQLite 本地迁移 009 和 WASM 快照格式 7 保存独立确认位置，Redb 使用同范围的确认记录。批次游标写入失败时，消息、副作用和初次确认基线一起回滚。

一轮差量累计达到确认批量上限时，SDK 在末片提交后发送 `messages.ackInbox`，默认上限为 10。每条已提交的设备条目计一次，每片越过空洞再计一次。收到成功回执后，按原认证范围保存请求中的完整 `max_qts`。例如两片合计 10 条并覆盖到 `9007199254741056`，末片后确认该位置。服务端仅清理认证设备中不高于该位置的条目。同范围的新旧回执交错到达时，本地保留较大位置。RPC 失败时保留本地应用进度，之后从原确认位置重新读取。

未满批时，运行时从第一批设备条目提交开始计 `qts_confirm_interval_secs`，默认五秒。末片提交后开始等待剩余的间隔，线路接收同时继续。比如首次差量只有两条，第一条在第 0 秒落库，末片在第 1 秒落库，确认约在第 5 秒发出。更换认证链路时按新差量覆盖范围重新计算。可重试的传输错误或 429、502 至 504 响应延后一轮间隔重试一次。

同一认证链路首次收到 `QTS_ACK_BEYOND_DELIVERED` 时，SDK 向更新监听器发布非致命 `SyncError`，从本地确认位置重新请求一页 `messages.getInbox`。例如已确认 17、已应用 23，该页覆盖 21，重新确认的上限为 21。回放保留现有应用位置。取件、账号基线与差量共用一个在途网络调用槽。该链路第二次遇到此错误后暂停确认，后续账号差量仍然使用持久化的确认位置。

原生应用匹配 `SdkUpdate::SyncError { reason: SyncErrorReason::AckBeyondDelivered, fatal: false }`。Web `set_update_listener` 的 `payloadJson` 与 FFI 的 `payload_json` 使用以下 JSON。

```json
{"kind":"sync_error","reason":"ack_beyond_delivered","fatal":false}
```

首轮差量完成后，同一认证链路上的连续 `UpdateQts` 与同包 PTS、SEQ 一起提交。比如两包分别推进 QTS 18 和 19，中间再次收到 18 时，待确认计数为两条。第一次实时推进时，SDK 同批保存此前位置作为确认基线。混合包提交失败会回滚消息与游标，等待账号差量恢复。实时确认复用批量阈值和五秒间隔。

实时设备 QTS 跳号时，SDK 先提交同包可应用的 PTS、SEQ，暂存待补的设备位置并等待 `gap_wait_timeout_ms`，默认 1,500 毫秒。例如已应用 17 时收到 20，等待后若仍落后，发送 `messages.getInbox(after_qts=17)`。第一页覆盖 18 时，下一页从 18 继续。每页只推进新覆盖的 QTS，保留该页提交时的 PTS、SEQ 和确认位置。覆盖空洞也按一次待确认计入阈值。

若在等待期内依次收到 18 和 19，SDK 把暂存的 20 与 19 一起提交并取消取件。待应用开放设备条目按位置去重，并由 `max_pending_updates` 设置上限。超出上限时按原认证范围从持久确认位置补做账号差量。

取件在途时，实时 QTS 暂存于当前链路，账号 PTS 和 SEQ 仍可提交。比如末片覆盖到 20，在途收到的 19 和 20 已由该页覆盖。SDK 随后回放连续的 21 并把它计入确认。

设备取件遇到临时故障时在同一认证链路退避重试，复用 `get_difference_retry_delays_secs`。默认间隔依次为 1、2、4、8 和 30 秒，随后沿用最后一档。比如应用位置 17 的请求两次收到 503，第三次仍从 17 取件。已提交其中一页时，后续从该页位置继续并重置退避。

账号差量报告设备位置超前时，SDK 核对 `client` 等于本轮请求的 QTS。比如请求 21、权威设备头为 19，本地把应用和确认位置原子复位至 19，保留 PTS 和 SEQ，提交后发出设备缺口事件，再从 19 请求差量。同一链路允许一次成功复位。

若该链路从 19 重发差量后又收到服务器头 17，SDK 保留第一次复位到 19 的记录，并清除该链路的剩余同步工作。后续差量触发和账号推送等待新链路。Web 和 FFI 收到以下致命事件。

```json
{"kind":"sync_error","reason":"position_ahead","queue":"qts","fatal":true}
```

实时设备取件按照同样规则复位并直接从 19 重新请求 `messages.getInbox`。设备缓冲以新的位置继续接收。账号队列仍按当前已提交位置应用。

确认修复使用本地确认位置取件时，同样可收到权威设备头。SDK 在原确认槽内完成复位，清除原待确认目标，再从新设备头读取。新回包包含更高位置时转入常规设备取件，提交后的数据才能参与确认。

实时取件及确认修复重发后若收到第二次有效 QTS 超前报告，沿用账号差量的链路停同步状态和致命事件。确认修复退出串行确认槽后先发布已提交复位，再发布致命事件。

`updates.getDifference` 使用请求字段 9 `from_state` 和响应字段 2 `sync_state` 容纳 64 位位置。已协商信封 v2 的连接能够从 `qts=4294967313` 等设备位置继续同步。新授权先调用 `updates.getState`，否则返回 `428 SYNC_BASELINE_REQUIRED`。若请求位置超前，`400 SYNC_POSITION_AHEAD` 的 `details` 给出队列名及客户端和服务端位置，位置编码为十进制字符串。任一队列还有数据时返回 `differenceSlice`。无数据且游标无变化时返回 `differenceEmpty`。需要重新获取快照时返回 `differenceTooLong`，并在 `sync_state` 给出恢复位置。未带 `from_state` 的请求仍走原有同步处理。未协商 v2 的连接发送 `from_state` 时返回 501。

例如客户端从 `from_state = {pts: 4294967327, seq: 4294967322, qts: 4294967313, date: 1764043200}` 续接，三个队列的分页上限均为 1。若首个分片返回 `sync_state = {pts: 4294967328, seq: 4294967323, qts: 4294967314, date: 1764043260}`，客户端应用本页后把该位置作为下一页的 `from_state`。

同一条认证连接只允许一个 v2 差量请求执行。参数校验通过后，请求在访问 PostgreSQL 前尝试占用连接的差量槽。重叠的有效请求立即返回 `409 SYNC_DIFFERENCE_IN_PROGRESS`。例如同一条连接的请求 A 在读取时，请求 B 收到 409，可在 A 返回后重试。同设备的另一条认证连接可以独立续拉。

已完成首次同步的授权在 `getState` 或 `getDifference` 成功时按授权范围刷新 `last_seen_at`。例如上次记录为 08:00，08:30 的再次同步保持原记录，09:01 的成功同步刷新到当前数据库时间。刷新沿用租户、宿主、用户、设备和授权 UUID，保留创建时间与首次同步时间。

账号设备的 v2 `updates.getState` 同时提交首次同步时间和一条 `im.device_ready` 持久任务。迁移 0115 将任务写入 `mp_platform.async_job`，以租户和 `device_ready:<app_id>:<user_id>:<device_id>:<auth_session_id>` 去重。IM 角色通过限定任务类型的函数写入。任务含数据库记录的首次同步时间，WebSocket 响应进入出站队列后具备领取资格，由异步任务领取器优先处理。已建立的历史基线保留原记录。

例如设备的授权 A 首次同步时任务写入失败，客户端仍收到当前同步位置，A 的首次同步时间与任务一起回滚。下一次 `getState` 可补齐两者。同一授权的两条连接同时重试时只产生一条任务。设备的另一授权 B 第一次同步时有独立的任务。

启用 IM 的 `worker` 或 `all` 角色使用平台的 `async_job_runner` 租约消费 `im.device_ready`，并只回收这一类型中断的任务。启动时使用 `DeviceReadyHooks::register_device_ready_hook` 登记具名钩子，再调用 `into_worker`。默认启动配置的钩子列表为空。

事件校验、幂等键和钩子调度由 `mp_im::device_ready` 提供，只需开启 `mp-im/server`。嵌入方领取 `DEVICE_READY_KIND` 后，把队列行的租户 UUID 和 JSON 载荷传入 `DeviceReady::from_released_payload`。调用 `DeviceReadyHooks::dispatch` 时，按注册顺序传递租户、宿主、账号、设备、授权 UUID 和首次同步时间。失败后由队列重试。已经调用过的钩子也可能再执行，因此副作用应按授权幂等。

```rust
use mp_im::device_ready::{DeviceReady, DeviceReadyHooks};
use serde_json::Value;
use uuid::Uuid;

// The caller has already claimed a released DeviceReady job from its queue.
async fn handle_device_ready(
    hooks: &DeviceReadyHooks,
    tenant_id: Uuid,
    payload: Value,
) -> Result<(), String> {
    let event = DeviceReady::from_released_payload(tenant_id, payload)?;
    hooks.dispatch(&event).await
}
```

例如欢迎消息钩子可用 `event.welcome_random_id()` 作为现有发送接口的去重键。对用户 `1001`、设备 `2002` 和授权 `3f2a1c9e-8b4d-4e6f-9a0b-1c2d3e4f5a6b`，键为 `7677139582161939134`。同一授权重试沿用此键，同设备的新授权计算独立的键。

凭证认证成功后，v2 WebSocket 在 PostgreSQL 补齐该授权缺少的同步会话行。新行的 `first_state_at` 为空。以同一授权重新认证时保留现有时间。首次从 `Pending` 进入 `Normal` 的连接按同一小时阈值刷新该授权，即使客户端尚未首次同步。普通和流式 RPC 都会触发这个检查，媒体请求与单纯的令牌恢复不触发。写入失败时记录宿主与事件类型，连接可以继续处理请求。

兼容和独立网关从已绑定的 Wire2 连接取得租户、应用、账号、设备及授权范围。首次认证与已验证的断线恢复共用同步会话补写逻辑。如果首次写入暂时失败，目标网关可在跨节点恢复后补齐该行。已有行的时间戳和首次同步状态保留。成功的 `getState` 响应入队后，共享分发器才释放同一授权的 `DeviceReady` 作业。 [活动写入](../../../crates/mp-im/src/envelope/activity.rs) [跨节点回归](../../../crates/mp-server/src/messaging/connection_adapter/tests/cross_node_resume.rs)

嵌入兼容认证时，用 `protocol::legacy_auth::LegacySessionAuthenticator` 接收宿主的 `LegacySessionAuthority`。宿主校验令牌和有效会话，并提供已经验证的身份。基座复核 Wire2 v2 应用绑定，在恢复或在线检查时把原租户、应用、账号、设备与会话坐标交给同一授权服务。拒绝和授权服务故障映射为各自的协议状态。 [独立接入示例](../../../crates/mp-im/tests/legacy_auth_contract.rs)

例如同设备授权 A 的最后活跃时间为 08:00，08:30 新建媒体连接仍保留 08:00。09:01 用 A 新建主连接并成功发送首个普通 RPC，A 刷新到当前数据库时间，同设备授权 B 保留自己的记录。

协议节点每小时扫描本机可收实时推送的 v2 主连接。按租户、宿主、协议账号、设备和授权 UUID 去重，分租户和宿主每批最多 500 条。只有 `last_seen_at` 早于数据库当前时间一天的现有会话才更新。媒体、尚未开启闸门、旧版及已离线连接保留原记录。若同一授权的两条主连接持续在线，到达写入阈值时仍只刷新同一行。关闭时结束当前批次并停止调度。

协商 v2 的连接在首次读取同步位置前打开自己的实时推送闸门。`getState` 经身份验证后打开。`getDifference` 先查当前授权的基线，基线存在才打开闸门并开始新的差量快照。举例来说，客户端基线检查等待期间设备队列从 QTS 24 追加到 25。此时实时闸门仍关闭，打开后建立的差量快照可补到 QTS 25。旧客户端沿用现有推送行为。

协商 v2 的 WebSocket 完成认证后以 `Pending` 登记。例如首个请求是 `invokeWithoutUpdates(file.getFsConfig)`，该连接成为 `FileTransferOnly`，后续非文件请求返回 403。首个合法非文件请求会选定 `Normal`，后续文件请求返回 403。流式入口也遵守同一角色规则和推送闸门。

文件协议宿主和 SDK 共用 `mp_kernel::im_file_id` 读取附件标识。`parse_binary_file_id` 返回 V3、V4 或 V5 的应用、文件和桶坐标，V5 还提供媒体关联字段。`parse_legacy_file_id` 保留旧式标识的哈希和文件 UUID 文本。 [格式示例](../../../crates/mp-kernel/tests/im_file_id.rs)

提供对象读写的宿主可实现 `mp_im::protocol::file_transfer::FileTransferHost`，把同一适配器传给 `FileUploadHandler::new` 和 `FileDownloadHandler::new`，并以需要认证的方式注册。适配器从已认证的 RPC 上下文解析租户和存储账号，按宿主策略读写文件。兼容宿主使用自己的 `FileService`，直连 S3 上传走预签名路径。 [兼容宿主调用](../../../crates/mp-server/src/messaging/file_gateway_handlers.rs) [独立接入示例](../../../crates/mp-im/tests/file_transfer_contract.rs)

共享上传处理器从实际写入的文件 ID 生成 `FileIdMeta`。例如 V5 请求的来源 UUID 为全零时，回执仍包含该 UUID。旧标识保留原哈希和文件 UUID 文本，格式未知时省略该元数据。下载可省略桶名以使用 `public`，也可同时传入两个范围端点。例如客户端请求第 10 到 99 字节、文件只有 15 字节时，回执标记实际返回的第 10 到 14 字节。 [格式回归](../../../crates/mp-im/src/protocol/file_metadata.rs) [范围回归](../../../crates/mp-server/tests/file_v5_protocol_rpc_test.rs)

分片上传宿主实现 `mp_im::protocol::file_multipart::MultipartUploadHost`，并将同一适配器交给四个 `FileMultipart*Handler::new`。每个方法以需要认证的方式注册，处理器将 RPC 上下文与已解码请求传给适配器。初始化使用实际分片规划和已保存媒体关系，上传分片回执带实际 ETag 和大小，完成返回已写入的对象路径。取消成功后回执为 `success=true`。 [独立接入示例](../../../crates/mp-im/tests/file_multipart_contract.rs) [兼容宿主注册](../../../crates/mp-server/src/messaging/file_gateway_handlers.rs)

`mp_im::protocol::file_gateway::file_handlers(access, transfer, multipart)` 返回兼容文件的 14 个 Wire2 方法及其认证和写入审计标记。宿主实现 `FileAccessHost` 提供文件系统配置、租户内 MD5 查询、签名 URL 和上传确认。兼容宿主使用共享方法清单调用平台注册表，并保留原目录属主校验。数据库关闭时 MD5 查询返回未命中，两个确认接口返回 `501`。 [文件访问示例](../../../crates/mp-im/tests/file_access_contract.rs) [兼容宿主直传合同](../../../crates/mp-server/tests/file_v5_protocol_rpc_test.rs)

`mp_im::protocol::legacy_upload::legacy_upload_handlers(host)` 注册八个旧版 `upload.*` RPC。宿主提供已认证的存储账号、桶配置、分片写入和范围读取。活动上传按租户、应用和账号映射客户端文件号，同一会话的操作串行执行。完成返回错误时保留已接受的分片回执，重试相同的分片可继续完成原存储会话。旧下载方可在同一租户和应用内读取唯一的已完成别名，多个账号重用同一编号时各自按账号解析。目录随进程持有。旧位置选择器、URL、CDN 标识和 MD5 回执由共享层解析和编码。 [独立接入示例](../../../crates/mp-im/tests/legacy_upload_contract.rs)

宿主可注册 `protocol::encrypted_file::MessagesUploadEncryptedFileHandler` 处理旧附件引用 RPC。该入口校验会话和文件选择器，按原格式返回数字文件 ID、会话访问哈希及密钥指纹。文件字节由文件传输服务处理。`protocol::legacy_numeric_id` 也供旧消息数字 ID 回退使用。 [注册示例](../../../crates/mp-server/src/messaging/message_ops_handlers/registration.rs) [回执用例](../../../crates/mp-im/src/protocol/encrypted_file.rs)

断线恢复使用原连接脱离时的角色和推送闸门。已打开闸门的主连接在 `SESSION(RESUMED)` 后重放未确认的 wire2 推送，随后可收实时推送。媒体连接恢复为 `FileTransferOnly`。其余 v2 连接以 `Pending` 重新选择角色并同步。更改 `im.envelope.v2` 协商结果时，原恢复令牌返回 `RESUME_BINDING_MISMATCH`，客户端可以用访问令牌重新认证。

配置同一 IM PostgreSQL 的节点共享 `ab_im.wire2_resume_sessions`。v2 连接脱离并提交快照后，另一节点可以在五分钟内用同一应用引用和 Noise 设备公钥兑换令牌。数据库按三个绑定值原子取走记录，随后服务端按原授权重新验证。错误应用或设备得到拒绝，原绑定仍可兑换。令牌只保存 SHA-256 哈希。共享存储故障时，客户端可用访问令牌重新认证并续拉。

WebSocket 关闭后的连接注销和恢复快照由协议服务的 Tokio 运行时执行。HTTP worker 即使已开始销毁自己的运行时，仍可提交已接收连接的清理。进程停止 HTTP 后再等待这些清理，最长五秒。超时会记录告警。

例如节点 A 的主连接断开前已投递 QTS 17，重连到节点 B 时服务端的设备确认位置为 QTS 12。节点 B 先重放未确认的 wire2 推送，新连接仍从空的已投递 QTS 开始。客户端应用 `updates.getDifference` 或 `messages.getInbox` 的结果后，再确认本连接实际收到的位置。

迁移 0114 增加共享缓存和过期索引。IM 应用角色可在租户事务内写入，取回由限定绑定的数据库函数完成。节点按小时分批清理已经过期的记录。

客户端和服务端通过当前连接的 `SessionHandle::has_capability` 查询 wire2 握手选中的能力。默认策略取客户端提出的能力和服务端支持能力的交集。重新建立连接时，以本次握手的选择为准。

信封 v2 的 Wire2 能力名为 `im.envelope.v2`。兼容宿主可以省略 `MP_WIRE2_ENVELOPE_V2_HOSTS`，独立网关需要至少一个宿主。两个入口都使用 `mp-im` 校验清单。非法或重复绑定在创建 IM 协议服务前返回配置错误，错误只包含设置名称和原因。每项使用握手的精确 `app_ref`、宿主的协议 `app_id` 和持有绑定的 `tenant_id`。以下示例将 `app_demo_sandbox` 绑定到协议 app 91。

```sh
export MP_WIRE2_ENVELOPE_V2_HOSTS='[{"app_ref":"app_demo_sandbox","app_id":91,"tenant_id":"00000000-0000-0000-0000-000000000001"}]'
```

初始凭据、延迟认证和恢复都要求 v2 连接的认证租户及协议 app 与启用项相符，匹配失败的连接无法使用该信封能力完成认证。已认证连接通过 `RpcContext::message_envelope_v2` 提供本次协商结果。同一宿主的旧客户端和列表之外的宿主继续走旧版 RPC。移除对应项并重启节点后，该宿主的新连接恢复旧版协商。原 v2 恢复令牌与新模式不符时，客户端重新用访问凭据登录。宿主切换时已有消息缓存兼容性和设备队列确认由 F5 继续验收。

## 7a. 会话生命周期

宿主可以用 `mp_im::ProtocolLifecycle` 管理同一运行周期的周期任务。例如，启动回调可返回 `Ok(vec![coordinator.spawn_managed()])`。调用 `stop` 时先传入宿主关闭信号，再在异步回调中等待连接与平台资源清理。直到两个阶段都完成，`is_running()` 才返回 `false`。关闭等待被取消后可以重新调用 `stop`，宿主回调需支持重试。 [兼容宿主接入](../../../crates/mp-server/src/messaging/protocol_server.rs) [独立网关接入](../../../crates/mp-im/src/bin/mp-im-gateway.rs)

| from | 动作 | to | 副作用 |
|---|---|---|---|
| — | 首次 `messages:send` / 用户打开客服页 | `open` | 分配 `user_map`、`miniapp_bot`（若无），建协议 chat |
| `open` | 用户撤销 `im.session` / 小程序 suspended / 用户删除 | `closed` | 用户端隐藏；开发者 send → 3801 |
| `open` | 运营封禁 | `banned` | 审计；两端均不可发送 |
| `closed` | 用户重新同意 `im.session` | `open` | 复用原 chat，历史可见 |

### 平台授权撤销

平台 Wire2 网关每 30 秒核对本机连接的 PostgreSQL 授权。启用 Redis 时，OAuth 撤销 worker 还会在确认任务已提交并完成后发布 `mp:im:revoke`。各网关收到通知后立即触发复核，并在 Redis 恢复订阅时补一次检查。频道使用与 `mp:revocation` 相同的部署命名空间。

用户主动撤销应用授权时，R1 的完成记录通过同一通知路径触发复核。受影响的是使用该应用用户 Bearer 建立的连接。关闭后原协议凭据和恢复票据都会被拒绝，同宿主的其他有效授权继续服务。

扫描按租户批量调用平台授权函数。设备会话、宿主会话、租户与宿主状态，以及 Bearer 客户端绑定的用户授权均按首连规则检查。确认当前授权失效后，网关先发加密的 `SESSION(REVOKED)`，再以 WebSocket 1008 关闭。数据库读取失败时记录诊断并等待下一轮复核。

例如，宿主调用 `dist.host_sessions.revoke` 清除用户 A 的会话。用户 A 的在线连接收到 `SESSION_REVOKED`，同宿主用户 B 的连接继续处理 RPC。关闭目标为撤销提交后 60 秒内。

### PostgreSQL 会话授权策略到期

授权策略、变更 outbox 和到期队列使用 IM 基线迁移中的表和索引。按 ADR-0007，核心刷新会话的写入保持独立。IM 到期 worker 领取前读取已提交的活跃会话，分批处理已经越过 `last_seen_at + TTL` 的租户、应用与账号。它补入缺少的队列记录，也提前仍未领取的未来排期。两个副本发现同一范围时依靠主键合并，现有租约保留。领取后在事务中复核当前策略和会话活动，撤销过期会话并登记对应通知。

<a id="im-session-outbox-alerts"></a>

### 会话 outbox 告警

- `AuthSessionOutboxFailures` 和 `AuthorizationPolicyEventOutboxFailures` 根据最近 10 分钟失败增量告警。检查相应 worker 的重试出队、数据库写入及消息总线回执。
- `AuthSessionOutboxDeliveryStalled` 和 `AuthorizationPolicyEventOutboxDeliveryStalled` 在上次确认距今超过 15 分钟且条件持续 5 分钟时触发。先确认队列有待处理记录，再核对租约、重试时间与总线连接。新的成功确认会清除告警。

## 8. 延后项（不在 v1）

群组 / 频道（`im-group`）、媒体消息、已读回执与撤回、E2EE（D15，P7 后评审）、联系人 / 好友、贴纸（feature `animation`）、多宿主同时投递、IM 内搜索、消息导出。

## 9. 配置

`PROTOCOL_SERVER_HOST/PORT`、`PROTOCOL_STORAGE_BACKEND`、`PROTOCOL_DEBUG` [搬: main.rs:574-588]、`IM_NOTIFY_DAILY_LIMIT`（20）、`IM_TEXT_MAX_CHARS`（2000）、`IM_MODERATION_MODE`（`keywords|external|off`）。

`UPDATES_CLUSTER_TOTAL_SHARDS` 控制 IM 集群分片数。`UPDATES_CLUSTER_NODE_ID` 指定实例节点号。预发 Deployment 通过 `MP_IM_POD_UID` 提供 Pod UID，未显式指定节点号时由 UID 派生正整数。集群注册、连接元数据以及鉴权和推送 outbox 租约复用同一身份。

## 10. 指标

沿用 [搬: `monitoring::SystemMetrics` 的 `connection_established/closed`、`message_sent/delivered`、`delivery_error`]；新增 `mp_im_open_send_total{kind,result}`、`mp_im_moderation_total{verdict}`、`mp_im_quota_rejected_total`。

## 11. 失败模式

| 场景 | 处理 |
|---|---|
| im 实例全部不可用 | `/v1/open/im/*` 写入消息到 `ab_im` 后推送失败，消息留离线队列；返回成功（`delivery:"queued"`） |
| 推送凭据失效（APNs 403） | 计数 `mp_im_push_credential_invalid_total{provider}` 并 notify TenantHostAdmin（`push_credential` 表无状态列，不改行）；消息仍可在用户下次连接时拉取 |
| 节点总线丢消息 | 客户端按 `update_state` pts 补差（[搬: `messaging/update_state.rs`]） |
| 映射缺失（宿主未启用 IM） | `ImDisabled`（3800，`details.reason=host_not_enabled`） |

## 12. 测试点

| 层 | 用例 |
|---|---|
| 构建 | `cargo check -p mp-server` 默认无 `im-protocol` 依赖（`cargo tree` 断言）；`--features im` 编译通过 |
| L1 | `tenant_app_id_mappings` 与 `run_for_app`：未映射 app_id 写入被拒（fail closed）；RLS 跨租户 0 行 |
| L2 | consent 无 `im.session` → 3801；`im_tier=none` → 3800；超月配额 → 3802 |
| L2 | 开发者 send → 在线用户 WSS 收到；离线用户推送桩被调用；用户回复触发 `im.message.received` webhook |
| L2 | 撤销 consent 后会话关闭、再次 send 3801；审核 Block 返回 `moderation_blocked` |

PostgreSQL 的旧版会话接口按宿主映射进入 `TenantTx::run_for_app`。例如读取宿主 301 的会话 71 时，`ab_im_app` 在事务内使用宿主 301 对应的租户，查询同时限定该租户和宿主。会话列表、置顶、计数和软删除复用同一规则，受限 PG17 合同用 Diesel Instrumentation 检查实际发出的 SQL。

协议消息 ID 的读取、删除、元数据更新及私聊历史删除复用该事务范围。例如宿主 401 和 402 均有协议消息 55 时，宿主 401 的更新只命中自身租户中的该条消息。历史用户参数继续限定双向参与者。元数据读写在同一事务持有行锁。

## P2P（ADR-0001）

独立网关和兼容网关共用 `mp-im/p2p` 的 PostgreSQL 对等端仓储及证书授权。独立网关注册 `p2p.peerRegister`、`p2p.peerList`、`p2p.peerGetEndpoint` 和 `p2p.peerUnregister`。启动前应用 IM 迁移，并通过平台证书密钥仓储发布签发公钥。运行时使用受限 IM 登录调用宿主映射、验签公钥和设备状态查询。

例如设备 B 用 Auth 签发的证书和设备私钥对端点 ID 签名，在网关 2 调用 `p2p.peerRegister`。服务同时提交端点和证书。相同宿主的设备 A 可在网关 1 按 B 的 IM 账号和设备查到端点。若替换端点 ID 后沿用原签名，注册返回 `PERMISSION_DENIED`。B 解除登记后，A 的下一次查询返回离线。

独立网关注册五个 `p2p.mailbox*` 方法，沿用同一个 PostgreSQL 租户事务和发送方授权。例如设备 A 把密文提交到网关 1，目标设备 B 从网关 2 或重连后的任一副本拉取。设备按已认证的账号和设备 ID 拉取，未确认的条目可重投。确认请求返回本次实际删除的 ID，重复确认返回未命中。服务使用密文字节数计量配额。

独立网关启动时及此后每 60 秒按配置的租户和宿主各清理最多 1,000 条过期记录，使用 `ab_im_app` 的租户事务。并发副本跳过已被锁定的行，平台 worker 继续使用相同的批量删除语句和原有工作租约。

服务端 `p2p/**`、`messaging/p2p_*` 处理器由 feature `im` 管理。`0105_ab_im_p2p` 迁移为 `ab_im.p2p_peers`、`ab_im.p2p_mailbox_items` 建立租户绑定与 RLS。PostgreSQL 仓储根据请求的协议 app 解析租户。全局邮箱过期清理由 `ab_im_worker` 执行。设备证书校验见 OpenSpec `f3-identity-base` 的 `identity/device-certificate`。行为规格见 `f5-im-p2p-runtime` 的 `p2p/peer-connectivity`。

对等端和邮箱按 app 读取、计算配额或删除时，查询同时绑定同一 `TenantTx` 解析出的 `tenant_id`。插入由映射触发器设置租户并通过 RLS 写检查。受限 PG17 契约以 Diesel Instrumentation 检查实际发出的 SQL。

`p2p.peerRegister` 在持久化前核对连接对应的平台租户、宿主、用户和设备，验证平台证书签名、设备端点签名及在线状态。无效证明返回 `PERMISSION_DENIED`（2）。授权依赖不可用时返回 `UNAVAILABLE`（8）。使用证书原文和设备签名构造请求。

`0112_peer_active_device_binding` 从 PostgreSQL 检查当前设备密钥。注册从主库复核证书状态，R4 吊销或设备公钥更换提交后，旧证书返回 `PERMISSION_DENIED`（2）。

```rust
let request = P2pPeerRegisterRequest {
    peer: Some(peer),
    ttl_seconds: 60,
    device_cert,
    endpoint_sig: device_signer.sign(endpoint_id.as_bytes()).to_bytes().to_vec(),
};
```

对等端 RPC 使用网关认证连接的 app。请求可省略 app 字段，显式提供时须匹配当前连接。

租户把 `p2p` 放入 `auth_policy.disabled_scopes` 后，注册、列表和端点查询直接返回 `PERMISSION_DENIED`（2）。每次请求读取当前策略，证书状态缓存的 5 秒窗口不影响策略生效。

`p2p.peerList` 的 `account_id` 省略或为 0 时返回当前 app 的在线对等端。正数可限定到该 app 内的一个账号。`p2p.peerList` 和 `p2p.peerGetEndpoint` 均由服务端比较调用账号与目标账号后返回 `same_user`。已到期的记录从列表移除，端点查询返回 `online=false`。注册给出非正数或溢出的 TTL 时返回 `VALIDATION_FAILED`（4）。

### 对等端证书吊销

启用 `im` 后，`worker` 和 `all` 角色通过 `p2p_peer_revocation` 在空闲时每 30 秒检查已吊销设备和已登记证书。任务按租户和宿主读取当前 F3 证书状态，使用已有 PostgreSQL 租约，每事务最多处理 1,000 条，满批后立即继续。跨租户设备清理函数随 `0110_p2p_peer_revocation` 安装。`0131` 增加精确证书版本的删除能力，仅 IM worker 角色获执行权限。

独立 `mp-im-gateway` 启动时检查一轮，随后每 30 秒检查已配置的租户与宿主。扫描与兼容 worker 共用证书复核和精确版本删除逻辑。迁移 `0134` 提供按宿主清理已吊销设备和过期事件的函数。数据库登录在扫描事务内切换到 `ab_im_worker` 执行，网关副本通过行锁跳过其他事务正在处理的记录。

`0111_p2p_peer_revocation_delivery` 在删除事务内记录无端点凭据的失效事件，保留 5 分钟供各节点读取。IM 节点只读取当前有认证业务连接的 app，常规每秒拉取一次，单 app 每批 256 条。收到满批后立即轮询。节点以连接的 app 身份发送 Wire2 `UpdateP2pPeerExpired`，其中 `reason=device_revoked`。其他 app 与文件传输连接不接收该事件。节点短时失去数据库连接时可续读尚在保留期内的记录。

独立和兼容网关通过 `mp-im::p2p::peer_revocation::delivery` 每 10 秒回扫近期记录，并按应用与事件 ID 去重。并行事务可能先提交 ID 较大的事件，回扫可补发之后才提交的较小 ID。宿主适配器负责确认租户、读取事件和选择在线接收连接。

例如设备更换 Ed25519 公钥后，worker 用现有证书核对新公钥并删除失效的发现记录。同宿主在线设备收到 `UpdateP2pPeerExpired`，可按 `peer.app_id`、`peer.account_id` 和 `peer.device_id` 从本地发现列表移除端点。网关按接收连接设置 `peer.same_user`。设备重新换取证书并完成注册后，节点跳过排队中的旧失效事件。

### 通话信令与邮箱

嵌入宿主可用 `mp_im::p2p::call::relay::GatewayCallRelay` 将现有 Wire2 `MessageServer` 接入通话 RPC。初始使用本机已认证设备连接。启用 Redis 后，宿主将 `local()` 提供给集群订阅端，并以 `set_cluster(Some(bridge))` 接通跨节点投递。集群停止时，`set_cluster(None)` 让已注册的处理器恢复本机投递。 [独立调用示例](../../../crates/mp-im/tests/p2p_call_relay_contract.rs)

进入离线邮箱的通话信令使用服务端接收时间，60 秒后查询即隐藏该条信令。下发确认的 `acked_at` 与该记录的创建时间一致。

`p2p.callRequest` 先生成所有目标设备的离线邀请，再以一次邮箱批量写入提交。任一目标触发配额失败时，整个邀请批次回滚。回执按请求目标顺序返回。

通话状态由迁移创建的 `ab_im.p2p_call_states` 持久化。仓储在 `TenantTx` 内同时绑定 app 与租户。状态变更比较原状态，并由同一条 `UPDATE … RETURNING` 返回写入版本。过期清理以 app、租户和更新时间限定范围。

通话状态默认保留 24 小时。启用 PostgreSQL IM 的 `worker` 和 `all` 进程在默认范围下通过 PostgreSQL 租约清理各宿主 app 的到期记录。清理复用 IM worker 角色，每事务最多删除 1,000 条，覆盖独立分配的正数宿主 app。保留窗口边界上的记录留到下一次清理。显式指定清理 app、要求显式 app 或关闭清理时，不启动跨 app 的任务。

网关使用 `p2p::call::cleanup_scope::P2pCallCleanupScopes` 判定清理开关和应用范围。两种网关都优先使用 `P2P_CALL_CLEANUP_APP_IDS`，也可用 `P2P_CALL_CLEANUP_REQUIRE_EXPLICIT_APP_IDS` 要求显式范围。独立网关将选中列表与自己的宿主清单取交集，交集为空即跳过。兼容网关在缺少显式列表时合并配置中的负数租户应用、每轮从仓储读取的负数映射和本地正数应用。 [范围与 PostgreSQL 合同](../../../crates/mp-server/tests/p2p_mailbox_postgres_test.rs)

兼容网关、独立网关和平台租约 worker 共用 `mp_im::p2p::call::postgres::expire_call_state_batch`。网关每轮对每个授权宿主执行一次清理，最多处理 1,000 条。遇到其他事务持有的行锁时跳过该行，同批仍可删除其他到期记录。 [租约 worker 调用示例](../../../crates/mp-server/src/p2p/call_cleanup.rs)

已获平台租户身份的连接使用认证 app 处理通话 RPC。请求省略 app 时沿用连接 app，显式指定其他 app 时返回 `PERMISSION_DENIED`（2）。

邮箱写入按平台连接的 app、发送账号和设备核对整批数据。拉取、查询状态和确认删除使用接收设备身份。拉取默认 100 条，上限 500 条。未确认的条目继续出现在后续拉取中。

`p2p.mailboxAckDelete` 按首次出现的次序处理请求 ID。`deleted_item_ids` 来自当次删除结果，其余请求 ID 进入 `missing_item_ids`。PostgreSQL 使用一条 `DELETE … RETURNING`，内存用同一互斥区删除并收集结果。

PostgreSQL 的 `p2p.mailboxPutBatch` 在写事务内调用 `0109_p2p_mailbox_sender` 提供的租户范围检查。发送方需绑定活跃设备和活跃账号，宿主和租户均须活跃且允许 `p2p`。设备行共享锁覆盖整批写入，与吊销同一设备的更新互斥。失效身份返回 `PERMISSION_DENIED`（2），授权查询故障返回 `UNAVAILABLE`（8）。

发送设备已有登记证书时，邮箱写入在持有设备行共享锁期间查主库复核该证书。发现记录清理后保留证书，以继续拒绝旧证明。新证书验证通过后替换同一设备的原证明。

每个 app 下的接收账号共享 100 MiB 邮箱密文配额。单设备、单条密文及单条文件引用各采用同一上限。RPC 使用实际密文字节计费，仓储兼容旧数据并采用历史记账和实际大小中的较大值。PostgreSQL 按 app 与账号稳定排序并取得事务级锁，在同一读已提交事务中写入并检查替换后的配额，任一超额回滚整批。内存仓储在同一互斥区检查并提交整个批次。

启用 `im` 时，`MP_ROLE=worker` 或 `all` 的进程运行 `p2p_mailbox_cleanup`。数据库登录角色需继承 `mp_platform_app` 以访问租约，并能切换到 `ab_im_worker` 以执行清理。任务用 PostgreSQL 租约和 fencing 保证同一时刻由一个实例执行，每事务最多删除 1,000 条，批次达到上限时立即处理下一批，其余情况每 60 秒轮询。`0108_p2p_mailbox_expiry` 提供跨 app 的到期索引。平台连接调用 `p2p.mailboxClearExpired` 时，截止时间最多取到服务器当前时间。

以下 PostgreSQL 17 授权示例中的 `platform_worker_login` 是实际运行 worker 的数据库登录角色。

```sql
GRANT mp_platform_app TO platform_worker_login;
GRANT ab_im_worker TO platform_worker_login WITH INHERIT FALSE, SET TRUE;
```

如果旧节点在 `public` 留下两张 P2P 表，迁移只导入已有宿主映射的数据，保留原表和原记录。启用新仓储前，对存在旧表的环境停掉旧节点的 P2P 写入，由旧表属主向 `mp_migrator` 授予 `SELECT`。该权限用于迁移读取旧记录。新仓储只访问 `ab_im`。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features im \
  --test p2p_mailbox_schema_contract_test --test p2p_mailbox_postgres_test
```

### 通话信令授权

独立与兼容网关共用 `mp-im` 的 PostgreSQL 通话状态、证书授权、设备级转发和 Redis 回执。独立入口注册七个通话状态及信令方法，并在原有 Redis 频道使用 `call_relay` 消息。远端匹配已认证的宿主、账号和设备后将密文交给 Wire2 连接，再回送投递确认。

例如设备 A 在网关 1 邀请网关 2 的设备 B，B 收到原始加密 offer，可原路返回 answer。B 断线时，新邀请按 60 秒信令有效期进入它的邮箱。对方离线后的挂断仍在同一 PostgreSQL 事务提交终态及该设备的邮箱条目。重连时，支持终态的客户端使用 `include_call_state=true` 拉取并确认。通话状态保留期默认 24 小时，独立网关仅清理配置中的租户和宿主。

平台设备以 `p2p.peerRegister` 登记证明。迁移 `0130` 为每个租户、宿主、账号和设备保存对应的签名证书。证书与对等端注册在同一事务写入。对等端发现 TTL 到期或设备注销发现，不改变证书自身有效期。

独立入口另提供 `p2p.callPublishDeviceKey`（800022）和 `p2p.callGetDeviceKey`（800023）。发布必须使用拥有该签名证明的 Wire2 设备。网关以 Auth 证书核验身份、签名和有效期，迁移 `0160` 按设备顺序写入版本。初次发布用版本 1，完全相同的当前版本重传可获原版本收据，同版本的其他内容与跨版本重放返回 `CALL_DEVICE_KEY_REVISION_CONFLICT`。

查询必须指定同一应用中的账号和设备。省略版本时查询最新记录，最新版本已过期时返回空结果。指定版本可以读取仍有效的历史公钥，用于核对离线信令。网关每次读取都重新核验目标证书，并将核验得到的设备引用和签名公钥随证明返回。目录不要求发现租约存续。受限角色可复验版本查询与撤销。 [SQL 合同](../../../scripts/test/p2p-call-device-keys.sql) [验收回执](../../../openspec/changes/standalone-web-im/evidence/local-web-call-device-key-directory.json)

`p2p.callGetDeviceKey` 在活跃设备查询自己且省略版本时返回 `owner_last_revision`。迁移 `0161` 提供这个版本查询。首次登记为 0，最新证明过期后仍返回其版本，设备撤销、查询其他设备或指定历史版本时不提供此字段。发布者以该值加一为下一版。 [续期回执](../../../openspec/changes/standalone-web-im/evidence/local-web-call-key-renewal.json)

`p2p.callRequest`、`p2p.callAccept`、`p2p.callSendSignal`、`p2p.callReject` 和 `p2p.callHangup` 在产生投递前，从 PostgreSQL 主库验证发送设备和所有目标设备的当前证书状态。任一证书缺失、到期、吊销或与映射不符，返回 `PERMISSION_DENIED`（2）。证书依赖出错返回 `UNAVAILABLE`（8）。旧的对等端记录通过再次调用 `p2p.peerRegister` 获得信令所需证书。

同网关的在线设备通过当前宿主、账号和设备匹配的 Wire2 连接接收 `UpdateP2pCallSignal`。连接进入接收业务更新状态后才参与投递。发起邀请先持久化 `ringing`，成功推送的设备获得 `P2P_ROUTE_RELAY` 回执。连接在推送时关闭，信令转入邮箱。

配置 Redis 集群推送时，本地没有目标连接的节点通过同一部署命名空间按宿主、账号和设备查找在线连接。节点仅在目标的 Wire2 推送已入队后确认本次投递。发送端在 700 毫秒内等待确认，同时受信令原始 60 秒有效期限制。超时时将加密信令写入邮箱。接收端按原信令标识去重，可处理在线入队成功但网关回执丢失后的邮箱重投。

例如 A 通过 `p2p.callSendSignal` 向离线的 B 发送 ICE 候选。A 与 B 都须已登记有效证书。服务器把 `P2pCallSignal` 的协议编码写入 B 的邮箱 `encrypted_payload`，内部 `encrypted_signal` 保持设备提交的密文。服务器按接收时间设置 60 秒有效期。平台 `p2p.mailboxPutBatch` 拒绝通话保留类型。

同一设备对和通话的不同 ICE 密文有独立的邮箱条目。网关对长度分隔的信令坐标和密文字节计算 SHA-256，生成固定长度的条目标识。重试同一候选时复用原密文字节，邮箱按同一标识更新该条目。收件设备可用拉取结果中的 `item_id` 分别确认候选。

拒绝、挂断在同一个租户事务中更新通话状态并写入每个其他参与设备的邮箱。事务提交后，在线设备也收到 `UpdateP2pCallState`。单个邮箱通知保留 60 秒，通话状态可由 `p2p.callGetState` 查询 24 小时。配额不足时终态和邮箱批次一并回滚。

例如设备 B 离线时，设备 A 挂断。B 重连后用 `p2p.mailboxPull` 设置 `include_call_state=true`，取得类型 `P2P_PAYLOAD_CALL_STATE` 的通知。SDK 解析 `UpdateP2pCallStateCtor`，保存 `ended` 后再调用 `p2p.mailboxAckDelete`。旧客户端省略该字段，仍可拉取原有信令和消息。服务端从邮箱分页中提前排除这类通知，并拒绝客户端通过 `p2p.mailboxPutBatch` 提交它。

### ICE 配置

`p2p.callGetIceServers` 校验请求的宿主与账号是否匹配当前认证连接，返回 STUN 和 TURN 地址及 Unix 毫秒时间戳 `expires_at`。`P2P_CALL_ICE_TTL_SECONDS` 缺失、无效或使过期时间溢出时使用 600 秒。

```env
P2P_CALL_STUN_URLS=stun:stun.example.com:3478
P2P_CALL_TURN_URLS=
P2P_CALL_ICE_TTL_SECONDS=600
```

`P2P_CALL_TURN_URLS` 为空或只含逗号与空白时，响应的 TURN 地址、用户名和凭据均为空。配置有效 TURN 地址后，认证账号可取得 `P2P_CALL_TURN_USERNAME` 和 `P2P_CALL_TURN_CREDENTIAL` 对应的值。

推送凭据接口 `tenant.host_apps.push_credentials.*` 由本模块实现（ADR-0001）。
