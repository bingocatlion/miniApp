# Design

## Context

- 动机与范围见 `proposal.md`；行为契约见 `specs/im/messaging-runtime`、`specs/im/push-delivery`、`specs/p2p/peer-connectivity`。
- 上游现状（`/Users/mac/Documents/agent-code-platform`）：
  - `crates/backend/src/messaging/`（75 个文件）、`updates/`（push / event_bus / backends / computation）、`cluster/`（Redis 注册、心跳 30s / 可疑 90s / 死亡 150s、故障转移）、`p2p/`（`peer.rs`、`call.rs`、`mailbox/`）；`crates/im-protocol`（`wire2/noise.rs` 为 `Noise_XK_25519_ChaChaPoly_SHA256`，`message_object.rs` 已有 `encryption_mode` 字段）。
  - 身份：`messaging/auth_handlers.rs` 暴露 `auth.register / login / signUp / signIn / sendCode / importWebTokenAuthorization / initPasskeyLogin` 等独立账号入口；`messaging/wire2_auth.rs::BackendSessionAuthenticator` 以网关 JWT + 可吊销 `auth_session_id` 认证；`services/auth.rs:81,255` 提供 `AuthLoginContext::server_issued` / `login_with_context`。
  - 推送：`updates/push/{apns,fcm}.rs`，无 Harmony 实现；凭据来自进程环境变量；`external_push_retry_worker.rs` 默认 3 次、退避基数 60s。
  - P2P 表 `p2p_peers`、`p2p_mailbox_items` 在 public schema、无 `tenant_id`；`ab_im.p2p_call_states` 已在 `ab_im` 且带租户触发器。
- DD 约束：`services/mp-im.md`（模块树 §2a、身份映射 §3、部署 §7、失败模式 §11）、`services/mp-server.md` §3 第 16 步 / §4 `MP_ROLE=im` / §9 健康检查、`migration/backend-copy-plan.md` §2–§6、`db/schema.md` §0100+ 与 §4 `push_credential`、`api/catalog.md` §4 `tenant.host_apps.push_credentials.*` 与 §7 `oauth.im.credentials`、`security/threat-model.md` TP-1 / TP-2、`_conventions/ids-time-config.md` §3 / §4。
- 前置：f2 已整体复制 `crates/backend` 并对 IM 代码加 `#[cfg(feature = "im")]`，建立 `mp-migrate` 条件迁移与 `TenantTx`；f3 提供设备会话 `mpdv_`、`mp_user`、宿主会话吊销、设备证书（`identity/device-certificate`）与 `revocation_job`。

## Goals / Non-Goals

**Goals:**
- 在 F 内把 IM 与 P2P 从“可编译”推进到“两个宿主用户经平台身份可真实收发、离线推送、直连”，且身份链路是最终形态，MVP5 只做产品化。
- 移植上游 IM / updates / 推送测试（24 个）与 P2P 测试（8 个）及其余 `im` 门控测试，全部在 CI `im` 组合下全绿。
- 在 F 内把 IM 代码从 `mp-server` 迁到独立 crate `crates/mp-im`，`main.rs` 中只保留 `#[cfg(feature = "im")]` 的一处装配。

**Non-Goals:**
- 客服 / 通知会话、`/v1/open/im/messages:send`、`/v1/open/notify:send`、审核钩子、`im_tier` 与月配额（MVP5）；`mp_im.miniapp_bot` 与 `mp_im.session` 只建表不使用。
- 群组、频道、媒体消息、已读回执（MVP5 / `im-group`）。
- E2EE 实现：首批信封携带兼容的 sealed 定义，启用前继续拒绝加密发送。
- 运营后台实时窗（`admin.realtime.credentials.issue`，MVP5）。

## Decisions

### D1. F 内完成 `mp-im` crate 拆分
- 做法：按 `services/mp-im.md` §2a 把 f2 复制进来的 `messaging/**`、`updates/**`、`cluster/**`、`p2p/**`、`tenant_tx.rs::run_for_app` 移到 `crates/mp-im/src/{protocol,routing,handlers,push,tenancy.rs,mapping.rs,p2p}`；`mp-server` 的 feature `im = ["dep:mp-im", "mp-im/server"]`；`main.rs:501-635` 的装配移入 `mp_im::start / stop`。
- 理由：F 已经要求 IM 运行态，继续把 22 万行留在 `mp-server` 内会让 MVP5 再搬一次；拆 crate 也让 `cargo tree` 反向断言简单。
- 备选：保持 `cfg` 门控留在 `mp-server`、MVP5 再拆（`backend-copy-plan.md` 原计划）——拒绝，原因同上。

共享投递模型、进程内排序去重、离线队列和同步 RPC 租户范围校验由 `mp-im/server` 提供。兼容入口注入原消息仓储和租户映射查询。排序和离线队列的后台任务由组件持有，释放实例时取消。Actix 消息适配随 `websocket` feature 启用。

协议设备记录与握手状态的存储由 `mp-im::protocol::storage` 提供。兼容网关保留原存储配置和调用路径。可复用的 `open_migrated_postgres` 为专用连接池固定 `ab_im` 搜索路径，用运行账号校验已迁移的设备和握手表。平台凭据签发继续在 Auth 的租户事务中分配标识。

兼容和独立网关的 P2P 证书吊销投递共用按应用分页、回扫及去重。宿主提供授权后的应用与接收连接。节点按事件 ID 去重，定期回扫仍保留的记录，以补发 ID 较小但后来提交的吊销事件。

`mp-im::p2p::call::relay::GatewayCallRelay` 接收通用 Wire2 消息服务，按应用、账号和设备的原范围投递。兼容宿主在 Redis 集群启停时安装或卸载中继。同一组已注册 RPC 持有共享中继入口。兼容入口的吊销广播也由 `mp-im` 按应用投递，宿主负责从连接目录选出在线账号。

两种网关共用本机在线信封授权的每小时维护任务。按租户和应用分批刷新超过一天的可推送授权，再由受限 IM 连接池执行过期 Wire2 恢复快照清理。

兼容网关与独立网关通过 `mp-im` 的协议生命周期管理启动和关闭。宿主提供周期任务、关闭信号和各自的清理回调。共享生命周期等待周期任务结算及宿主清理后才标记停止。取消等待时保留正在关闭的运行周期，下次调用继续收尾。

共享 `routing::message_deletion::rpc` 执行兼容 `messages.deleteMessages`。它要求显式的连接应用并校验撤回请求的 120 秒时间窗，检查原生候选与请求应用及 ID 一致，并依次确认私聊参与关系或当前群成员权限。宿主提供预读会话、原生 UUID 删除回执、快照重算、Updates 和审计。共享处理器使用实际删除结果向账号投影消息 ID，按各账号实际收到的 ID 数推进 PTS。会话状态更新复用同一个接收范围。

四条兼容消息变更和十一条表情、反应、对端设置和草稿入口由 `mp-im` 按生产注册次序提供。宿主注入删除仓储和置顶审计。撤回时限、认证、变更标记及超时沿用原合同。置顶保留审计和空 Updates 回执。旧版编辑及反应写入在解码前返回 501。表情和状态目录沿用各自的解码、校验及未实现响应。

七条兼容联系人入口的请求校验、导入规范化、互为联系人判定、删除过滤、拉黑目标校验和协议分页由 `mp-im::protocol::contacts` 编排。兼容宿主通过 `ContactStore` 桥接现有仓储。六条联系人目录保留原顺序，`contacts.getBlocked` 仍在账号目录的原注册位置。状态查询继续返回原有 501。

兼容资料入口通过 `FullUserHost` 注入平台资料投影、旧账号目录和本地在线状态。已验证的平台会话只查询当前租户和宿主的资料，范围外目标返回 404，在线状态也按宿主读取。旧账号身份保留原回源路径。隐私读写由 `mp-im::protocol::privacy` 校验并生成响应，通过 `PrivacyStore` 复用原仓储。替换操作在整批校验通过后执行，响应采用实际回读结果。

旧账号的资料修改、用户名查询和修改、软删除由 `mp-im::protocol::legacy_account` 编排。共享层根据分发器确认的身份选择旧账号路径。平台会话调用这四个方法时返回 501，资料写入及账号生命周期走平台入口。旧账号继续由兼容宿主提供现有映射、原生仓储和连接目录，软删除成功后才清理连接及映射。

五个兼容 `photos.*` 方法由 `mp-im::protocol::legacy_photo` 提供。宿主注入旧账号映射和头像引用仓储。已验证的平台会话调用这些旧入口时返回 501。`photos.uploadContactProfilePhoto` 的兼容写入只接受当前账号，因为该仓储保存的是账号公开头像。其他账号的相片需要独立的联系人覆盖能力。旧头像引用、数字相片号和回包格式沿用原协议。

兼容账号目录由 `mp-im::protocol::account_methods` 汇总。宿主注入资料、隐私、联系人黑名单及相片所需的适配器。21 个尚无可用账号状态实现的方法按原顺序检查登录及请求格式，再返回 501。`account.getTmpPassword` 保留旧账号兼容回包，平台会话在生成回包前返回 501。平台设备凭据通过 Auth 的签发入口取得。

消息和杂项的固定回包目录由 `mp-im::protocol::fallback` 提供。宿主注入描述符查询和注册回调，方法名称、鉴权和写操作标记使用生成的描述符。消息目录的三条信封入口由宿主按运行配置注入。杂项目录按描述符的支持状态及显式跳过项选取回退入口。固定回包保留原 501 文案与期限，注册回调继续在各自的宿主模块调用。

兼容会话筛选和收藏置顶的注册、协议校验及固定响应由 `mp-im::protocol::dialog_methods` 提供。讨论已读由 `mp-im::protocol::read_state` 先要求显式租户和应用，再由宿主校验映射及对端成员关系。缺少状态实现时对应入口仍返回原 501。

兼容和独立网关复用 `mp-im` 的 Wire2 宿主清单解析及绑定校验。独立入口要求至少一项，兼容入口允许省略。JSON 格式错误、非法或重复绑定在创建 IM 服务前返回配置错误。

两种网关向 `Wire2SocketRuntime` 注入受限 PostgreSQL 连接池。共享运行时在成功绑定或恢复 v2 连接后，以在线注册表中的授权范围补写缺失的同步会话行。插入保留已有行的时间戳和首次同步状态。共享分发器在主连接角色选定及首同步响应成功入队后分别处理活动刷新和 `DeviceReady` 释放。

兼容凭据的 Wire2 鉴权流程由 `mp-im::protocol::legacy_auth` 提供。基座匹配协商后的 v2 租户与应用，并将恢复时的原会话坐标交给宿主授权服务。`mp-server` 适配原访问令牌、有效会话仓储和策略。平台签发的 IM JWT 仍由平台设备授权入口验证。

已认证的 `auth.logout`、`auth.logOut` 和 `account.setAuthorizationTTL` 使用 `mp-im::protocol::account_session`。共享处理器只接受网关已绑定的授权坐标，并保留两个登出方法各自的应答格式。更新 TTL 时先核对当前租户和应用，再解码请求。`mp-server` 提供耐久撤销、outbox、应用映射及授权策略写入。独立宿主可在接入这些授权服务后注册相同处理器。

Updates 配置中心和跨存储迁移工具由 `mp-im/server` 提供。Redis 配置中心随 `redis-cache` 启用，保留原键名、版本和通知格式。每个实例有独立的通知来源标识，释放实例后结束其订阅。迁移工具接收源与目标 `UpdatesTraitBundle` 及调用方选定的分区。平台兼容入口继续导出原路径。

兼容消息路由由 `mp-im::routing::router` 提供。宿主通过 `MessageRouterHost` 提供连接目录、授权查询和协议投递。频道地址中的 app ID 同时传给权限检查和频道投递。路由持有进程内队列、排序及清理任务，共享实现可以用基础 `server` feature 独立构建。

跨端设备登记、切换与消息连续性以及兼容传输故障处理随 `mp-im/server` 提供。两组实例内状态使用共享消息模型。`mp-server::messaging` 保留原导入路径，传输健康检查沿用兼容代码的模拟行为。

兼容存储保留评估使用 `mp-im/server` 的读取与完整性接口。宿主传入当前仓储和校验器。容量估算、分页和错误编码继续对应原存储接口。

兼容搜索随 `mp-im/server` 提供。实例接收由宿主认证的应用与账号范围、消息读取器和加密适配器。范围约束入索引记录和返回结果，并使联想词与重建只作用于该范围。索引重建完成整批后原子替换原索引，兼容宿主继续提供原数据类型和错误映射。

本机在线设备筛选由 `mp-im::push::device_presence` 提供。兼容 Updates 回调同步读取 Wire2 在线目录，按应用和账号返回去重设备。独立网关的本机查询和 Redis 跨节点查询在每个节点使用同一筛选。兼容宿主保有未读数的业务仓储适配。

兼容投递性能组件由 `mp-im::routing::performance` 提供。连接池和延迟统计可独立调用，原兼容模拟回执沿用原消息类型。实例持有自己的周期监控任务，释放实例后本机监控结束。正式端到端指标来自实际 Wire2 流量。

兼容路由和 HTTP 发送使用 `mp-im::routing::authorization` 的目标范围与领域授权规则。宿主提供账号状态、租户、成员仓储和订阅目录，Casbin 适配器使用同一范围校验及权限资源名。带应用范围的频道请求解析完整的应用和频道 ID，历史无应用入口仍可读取旧频道仓储。

兼容权限集成器由 `mp-im::routing::permission_integrator` 提供。宿主通过 `LegacySenderAuthorization` 接入发送授权。共享集成器按账号、资源和动作三个字段匹配进程内策略，诊断列表沿用旧字符串格式。`mp-server` 从原路径提供绑定平台授权服务的类型。

Updates 的实时保留调度由 `mp-im::updates::cleanup::scheduler` 提供。宿主传入已提交的位置、频道活跃状态、清理配置、仓储和当前时间。共享调度在对应分片构造任务，依赖仓储按原 ID 幂等提交。兼容宿主使用待处理状态计数刷新原分片指标。

兼容账号和频道的位置分配由 `mp-im::updates::write::positions` 负责。账号按应用和账号推进全部 PTS 覆盖范围，再分配一次账号 SEQ。频道按应用和频道推进一个 PTS。共享分配器使用调用方选择的仓储或兼容内存状态，并将仓储错误交给宿主。宿主保留默认应用解析及旧零位置应答。事务发送在消息事务内完成位置分配。

同一个分配器处理旧版账号 QTS，保留兼容内存设备零和仓储账号计数两种既有范围。`mp-im::updates::write::device_seq_queue` 复用原生事务、分步入队和重放组件。原生事务提交后才发布设备批次通知，重放恢复保留状态后读取未确认记录。宿主注入实际生产者，成功返回后更新保留清理和指标。

`mp-im::updates::write::committed` 使用事务返回的 Updates 选择账号推送、频道事件或原零 PTS 入口。账号推送使用存储的账号 SEQ，并在推送成功后安排保留清理。频道事件按消息类别和当前应用发布。账号状态通知保持在线投递格式。宿主接入传输、追踪、兼容写入与保留调度。

兼容群管理的固定写操作由 `mp-im::protocol::legacy_chat` 提供方法清单和原 501 处理器，宿主继续绑定原平台目录。`mp-im::updates::channel_rpc` 提供频道补差处理器、默认拒绝和创建者或活跃成员规则。兼容宿主注入有效频道及成员查询、差量仓储和观测回调。频道访问通过后，在同一个应用范围读取位置及差量。

兼容消息查询由 `mp-im::protocol::message_queries` 按原次序生成方法元数据。宿主接入消息、会话、群组的原生仓储。按协议 ID 读消息时，`mp-im` 决定近期流读取、索引补查和首个候选的选择，两个阶段复用当前应用的群和频道成员范围。宿主负责原生记录解码及兼容消息投影。

兼容文本 `messages.sendMessage` 由 `mp-im::routing::send::single` 在宿主认证后选择投递流、构造存储计划并完成回包。宿主提供群成员查询、原生 `SendStore` 和认证、路由及持久化追踪。共享层决定提交后投递、快照和审计顺序，幂等重试复用原 ID 和时间。独立网关保留信封 v2 的规范发送流程。

媒体、相册和转发共用 `mp-im` 的批次执行入口。共享层在写入前校验参数及调用对应的成员授权，按请求顺序构造消息与幂等键，并根据事务结果安排投递、会话更新和回包。频道回执使用批次末条的 PTS，账号媒体回执提示客户端补差。转发到群聊时生成发送方账号更新，转发到频道时只处理提交后的投递。宿主注入原事务、会话和审计适配器。

兼容发送存储计划、已写入更新投影及分开写入的执行顺序由 `mp-im` 提供。共享层在接收方分配位置前先按请求顺序写消息。事务写入也由共享层编排整批查重、账号升序加锁、消息与 Updates 写入和并发重试。PostgreSQL 注入原租户事务及 SQL 操作。并发重复写入时先回滚，再重开一次事务。两条路径共用接收方去重和事件格式。

兼容转发涉及群时，在消息写入和位置分配前核对每个群端点在生效应用下的成员资格。`mp-im` 按来源、目标顺序调用宿主授权，同一个群只校验一次。当前应用的成员缺失时返回 403。转发到群时继续使用既有发送方更新及引用载荷。

`messages.sendScreenshotNotification` 使用同一个单条消息宿主契约。共享层校验私聊目标、回复引用和幂等键，生成截图服务消息并在首次提交后投递和更新快照。重试返回原消息 ID、时间和零 SEQ。

兼容会话快照及其消息更新、已读水位、置顶排序和分页由 `mp-im::routing::dialog_state` 提供。原宿主路径重新导出同一数据类型和规则。宿主负责选取已授权的会话、仓储读写与 Updates 扇出。

兼容 `messages.getPinnedDialogs` 按连接应用和账号读取置顶快照。旧会话继续用既有的账号应用编号回退。群和频道使用该应用的资料及当前授权。私聊顶部消息和计数只使用当前应用的双方记录。已记录的顶部位置优先按精确 ID 读取，最近窗口缺失时按索引补查并重新核对会话坐标。顶部为空时可选同一会话内的最新有效消息。

兼容置顶和重排在读取顺序或写入状态前，以连接的生效应用校验请求对端。群须具备本应用成员资格，频道须为本应用的成员或创建者。重排先校验全部显式对端，合并时跳过已失权快照，并使用同一顺序生成写入和 Updates。规范 Wire2 私聊继续通过原事务提交会话状态及账号 SEQ。

兼容 `folders.editPeerFolders` 在整批提交前验证选择器、文件夹编号和当前应用内的群频道权限。原请求顺序用于协议 Updates，同一对端出现多次时持久化最后一项。PostgreSQL 在租户事务内更新目标快照并取得状态，ScyllaDB 使用完整快照主键的日志批次。成功提交后才分配账号同步位置。旧私聊快照仍使用已有的所有者优先回退。

兼容 `messages.getDialogs` 对群使用当前应用内的成员列表，对频道和私聊使用各自的范围校验。先用可见集合计算总数，再按共享键排序和处理游标，最后加载当前页消息。已从可见集合移除的快照仍需通过应用内的授权才可提供存储游标边界。

`messages.getPeerDialogs` 的兼容结果按连接应用和会话双方读取最近私聊。PostgreSQL 在租户事务内筛选，ScyllaDB 按相同应用分别读取两个方向后按时间合并。旧连接和协商 Wire2 的 `result` 共享选择器和投影，规范快照附加在相同响应中。

收藏会话的父对端、批量 ID 和游标经当前应用校验。父对端同时限定群或频道类型与编号。按列表中可见的带类型游标续页，无匹配行时按请求位置处理。宿主读取已授权的群和频道，`mp-im` 处理选择器、分页和协议回包。

兼容 `messages.markDialogUnread` 与 `messages.getDialogUnreadMarks` 在相同生效应用下授权对端和父对端、读取及修改标记，并向该应用推进账号 Updates。共享层保留原有标记及对端格式。仓储对每个标记独立写入，避免两个设备同时修改不同会话时相互覆盖。默认应用可继续读取原隐私规则中的历史标记，单项清除优先于原规则；其他应用使用各自的标记分区。

兼容 `messages.readHistory` 的旧版私聊和群聊由 `mp-im::routing::read_history` 编排。宿主提供群成员权限、会话仓储和 Updates 写入。共享路径按连接应用和账号读写，并在重复确认时沿用已有位置。旧版回执保留原位置范围，规范信封回执继续使用 64 位 PTS。

兼容 `messages.readMessageContents` 也由 `mp-im` 编排。连接所属应用同时确定 PTS 分配、内容元数据更新和账号补差分区。宿主提供存储及发布接口，回执沿用原来的字段宽度及计数。

兼容 Rust 频道已读处理器的水位、频道 PTS 和两条已读更新由 `mp-im::routing::read_history::channel` 编排。应用与频道共同定位分区。当前 Wire2 注册表按 D10 保留 `channels.readHistory` 和 `channels.readMessageContents` 的退役状态。

兼容消息已读目录由 `mp-im::protocol::read_state` 提供。目录保留原方法次序、认证及变更标记，并直接提供无存储依赖的提及已读校验和接收位置回执。宿主继续为讨论、历史、内容已读、群资料和输入状态注入各自的仓储及 Updates。兼容手动未读的读写共享 `DialogUnreadMarkHost`。共享处理器先用连接账号和应用授权目标与父对端，列表去重并过滤离开后的会话，写入成功后发布账号更新。

`mp-im::routing` 提供兼容协议的用户、群组和频道对端解析。`routing::history` 提供旧版历史的分页坐标和响应编码，兼容入口也用同一选择器识别显式的 V2 坐标。宿主负责应用映射、群组及频道成员权限和源仓储。

ScyllaDB 兼容宿主通过 `mp-im::routing::envelope_read` 选择四个会话和历史 RPC 的读路径。宿主在网关注册时传入 ScyllaDB 原生处理器及 PostgreSQL 信封处理器。共享层使用当前已认证连接的协商结果和请求坐标决定调用，并按原编号和时限注册。

`mp-im::routing::history::lookup` 编排 `messages.getMessages`。共享层按连接应用和账号解码与排序。PostgreSQL 最近账号记录在租户事务内按连接应用读取，再应用数量上限。ScyllaDB 按连接应用分页读取发出记录和收到的私聊，再通过有界窗口按时间合并。最近记录保留对未建立原生索引的旧消息 ID 的兼容。未命中 ID 走宿主的应用索引。两条路径对每个候选验证持久记录和目标应用。私聊检查双方身份，群组和频道使用宿主提供的当前会话权限。一次请求复用已读取的群组及频道权限范围。

`mp-im::routing::history::replies` 提供 `messages.getReplies` 的参数校验、旧数据回复关系和回执编码。宿主提供授权范围和仓储。PostgreSQL 私聊在同一租户和应用内匹配双方、父消息与有效内容，筛选后分页。其他兼容查询沿用有界近期记录，并在应用偏移前匹配回复关系。

`mp-im::routing::history::discussion` 提供 `messages.getDiscussionMessage` 的请求校验、父消息与回复选择和回执。私聊讨论与回复查询共用租户、应用、双方账号和有效内容的仓储范围。PostgreSQL 同页选取父消息和直接回复，消息 ID 有历史映射时走近期兼容读取。讨论的出站位置和未读数量只依据当前返回页计算。

`mp-im::routing::history::recent` 提供 `messages.getUnreadMentions` 和 `messages.getRecentLocations` 的请求校验、消息分类和回执。兼容宿主在完成应用绑定及对端授权后加载有界近期记录。私聊先确定双方及两个方向，群和频道按已授权会话读取。未读提及按账号已读标记及发送方向过滤，再应用协议 ID 边界与偏移。近期位置在匹配位置类型或旧标记后应用页大小。

`mp-im::routing::history::views` 提供兼容 `messages.getMessagesViews` 的参数校验、三类计数和回应。宿主注入已授权会话的有界近期记录，私聊使用双方收发范围。输出按原始 ID 顺序保留重复项，未找到的 ID 使用零计数。计数写入仍按原兼容接口错误返回。

`mp-im::routing::chat_details` 提供兼容 `messages.getFullChat` 的参数校验和群资料回执。宿主使用认证租户和应用核对绑定，按应用读取成员权限、群资料与每一页成员。PostgreSQL 群资料及成员读取复用已有应用租户事务。RPC 回执保留群角色、邀请人和成员时间的旧版格式。

兼容群文本、媒体和相册发送以及批量撤回使用同一个生效应用查询成员资格和每一页接收者，并以该应用写入消息和账号 Updates。成员归并复用 `mp-im` 的分页规则。撤回在选中消息和接收者范围都完成授权后才执行删除。其他应用的同号群成员不参与授权、投递或位置推进。

兼容宿主和 SDK 共用 `mp-kernel::im_file_id` 解码文件标识。共享层提供 V3 到 V5 的二进制布局和旧式分隔字段。两端按原入口顺序判定格式，将数值和 UUID 转成各自的现有 API 类型。迁移包包括这份共享源代码。

兼容 `file.upload` 和 `file.download` 由 `mp-im` 解码和回包。上传 `FileIdMeta` 来自已保存的标识，V1、V3、V4 和 V5 沿用原回执格式。下载同时校验两个范围端点是否存在，并用对象存储返回的范围生成回执。宿主实现 `FileTransferHost`，解析已验证账号并提供文件策略、仓储及对象存储。

兼容分片上传的初始化、写入分片、完成和取消使用 `mp-im` 的方法 ID、解码和回执。宿主通过 `MultipartUploadHost` 接收认证上下文，保有存储会话和原文件服务策略。共享回执使用底层返回的分片规划、ETag、对象路径和媒体关联。

兼容文件系统配置、MD5、预签名及上传确认也通过 `mp-im` 注册。三个存储适配器生成 14 个共享方法及认证、审计标记。平台继续提供账号映射、仓储和对象签名，并保留无数据库模式下 MD5 未命中及上传确认 `501`。

八个 legacy `upload.*` 处理器通过 `mp-im::protocol::legacy_upload` 共用进程内的分片和文件别名目录。活动上传由租户、认证应用、存储账号和客户端文件号共同定位。已完成的唯一别名兼容同租户、同应用的接收方读取，冲突的别名仅按各自存储账号解析。同一目录记录串行推进分片和完成，完成失败保留活动会话及回执。平台注入真实存储及账号映射。

旧 `messages.uploadEncryptedFile` 的附件引用处理器由 `mp-im` 提供，归宿主注册并执行认证。文件引用和会话坐标沿用原有数值映射，三种选择器保持各自的密钥指纹。兼容消息的旧数字 ID 回退复用同一映射。

兼容连接目录随 `mp-im/websocket` 提供。共享目录维护用户、设备、协议账号与订阅关系，按认证应用查询在线连接，并按授权逐条解除连接。宿主把活跃连接和投递计数接到自身指标。原平台入口使用同一个 `SystemMetrics` 实例接收连接目录与 WSS actor 指标。

兼容与独立入口共用 `Wire2WebSocketLink` 的入站接线与断连保存。`Wire2SocketRuntime` 注入消息服务、凭据验证器和宿主策略。共享接线完成临时设备登记、验证后的推送绑定和 RPC 分发。宿主可通过角色与同步回执观察器处理应用活动，通过绑定成功回调维护平台在线目录及设备事件。

可复用的 IM RPC 注册表由 `mp-im::routing::rpc_registry` 提供。同步和异步分发沿用既有鉴权、限流、审计、指标和取消契约。平台注入生成的方法清单、Redis 频控适配和指标接收端。兼容入口继续按注册调用方校验旧方法清单的模块归属。

独立入口在监听前用其业务方法清单接入共享注册表。会话同步、私聊、设备令牌和 P2P 的一元 RPC 保留各自的处理时限和异步取消方式。两个入口使用相同的滑动窗口与审计实现。独立入口按原有 `RATE_LIMIT_BACKEND` 配置选择本机或共享 Redis 窗口，并随进程清理本机过期窗口。

独立网关压测复用 `scripts/gates/im-load.sh`。真实 Auth 按设备会话发凭据，SDK 验证每条会话持续认证。网关用按日志级别启用的遥测记录设备登记数、本机 WebSocket 出站入队及已提交入站消息进入离线派发队列的耗时。离线派发队列接收任务后再检查设备在线状态。失败重试另测 PostgreSQL 事务提交耗时，并通过独立的 worker 连接核对持久化结果和退避时间。性能记录包括断线设备清理，并分别保存两个入口的实测数据。

预发 G3 的输入指定已发布的 WSS 入口 `expectedEndpoint`。两份凭据均须匹配该入口，SDK 在开始 Noise 握手前执行比较。匹配时沿用 Auth 返回的 Noise 公钥。成功回执登记已验证入口、协议版本、应用及消息位置。

兼容通知的路由即时释放首条消息，以映射后的协议账号投递。宿主先生成并记录一次应用内更新，再发送已准备的更新包。进程内重试复用原应用、协议账号与 PTS/SEQ。重试在退避到期后执行，耗尽次数时释放队列记录。

兼容宿主通过 Wire2 注册表检查原账号和应用的连接是否可推送。路由定时检查到期队列，连接尚未完成 v2 同步时保留原尝试次数。停止兼容宿主时先回收重投任务，再关闭协议服务。

兼容账号与频道广播由 `mp-im::routing::broadcast` 生成旧版通知并扇出。本机默认应用或明确的频道应用同时用于位置分配、差量记录和在线连接筛选。宿主注入 Updates 计数器和差量队列。账号位置分配失败或频道计数失败会结束该项投递。

`mp-im::protocol` 提供 DH 配置和 `initConnection` 处理器。生产白名单只允许嵌套查询 DH 配置。共享注册表将外层认证上下文传给嵌套查询。查询成功后，宿主使用共享 PostgreSQL 仓储保存设备资料。兼容宿主也可接入原有 ScyllaDB 仓储。独立网关将已认证的租户和应用与启动时验证的宿主列表匹配。

`mp-im::protocol::delivery_ack` 提供两种兼容确认 RPC，宿主注入默认应用和按设备划分的 Updates 仓储。共享 SEQ 清理器按已提交游标删除 L1 记录，重试同一正数确认时也会执行该清理。独立网关的消息信封 v2 继续使用它自己的同步确认方法。

兼容 `messages.getHistory` 通过 `HistoryReadHost` 注入租户绑定校验、仓储和协议投影。共享入口以原连接坐标分派显式 V2 会话和旧版对端。私聊按应用与双方账号在仓储分页，群频道使用同应用授权候选，依次应用历史窗口、页大小和消息投影。

兼容的回复、讨论、未读提及、近期位置和浏览计数以同一连接范围进入共享查询。`LegacyHistoryQueryHost` 提供授权房间和双向私聊候选。共享层按请求选择私聊原生分页或兼容窗口，并按各方法生成回包。原生回复与讨论结果已在仓储内完成选择。

兼容群资料的批量查询按连接应用和账号读取可见集合。共享查询核对批量上限，按请求顺序选择并去重。完整群资料共用历史入口的连接范围解析，在读取前核对租户绑定和当前群成员资格。宿主提供授权群资料及成员仓储。

L1 回执的登记和结算通过 `mp-im::updates::write::delivery_acks::DeviceDeliveryAcks` 共用。宿主解析默认应用、传入设备分区及原仓储，并根据结算结果记录指标。收到乱序帧回执时只清理该帧覆盖的记录，旧的无起点回执保留原队列供重放。

Updates 清理协调器、保留扫描器、任务执行器和失败恢复组件由 `mp-im::updates::cleanup` 提供。共享工厂根据现有配置和存储组装兼容后台循环。平台接入现有指标、启动和关闭入口。协调器先持久化运行状态，写入出错时跳过对应清理，继续处理同批任务。

共享清理存储契约提供 `claim_pending` 和 `requeue_failed`。各后端在同一次条件更新内检查状态与尝试范围。重复插入相同任务 ID 保留已有状态。ScyllaDB 以任务 ID 定位轻量事务行，从旧版按状态分区的表分页复制任务。完成标记控制清理仓储就绪。回填重跑不会恢复新存储中已归档的任务。

Updates 死信的记录、存储契约、内存与 PostgreSQL 仓储、重放 worker 由 `mp-im::updates::event_bus` 提供。PostgreSQL 适配器显式使用迁移创建的 `ab_im.updates_dead_letters`，启动时只校验所需列。写入以事件的 app ID 解析并绑定租户。自动重放的跨租户扫描和状态更新在各自事务内切换至 `ab_im_worker`。普通列表、取出和清理沿用调用连接的 RLS 范围。宿主注入死信存储、Updates 仓储组合及可选的事件生产者。兼容宿主提供连接池、环境配置、启动和关闭入口。

自动重放在执行前条件领取一条到期记录。PostgreSQL 和内存仓储记录 120 秒领取期限，允许其他 worker 接管超时记录。完成结果、失败退避和终止均使用领取标记条件提交。旧领取写回时返回未更新。

`mp-im` 消费同一批事件时，先按到达顺序处理控制事件，再分别按账号 PTS、设备 QTS 和频道 PTS 分区排序并处理写入。回调提供实际写入、投递与死信保存。已领取后写入失败的事件直接进入死信，避免再次去重时掩盖原错误。新死信使用跨进程唯一 ID，已有记录的 ID 按原值读取。

`UpdatesEventDispatcher` 复用同一分派规则处理 Basu 和 NATS 的已解码事件。共享层选择写入、设备生命周期和策略版本处理器，宿主注入仓储、设备补投指标、推送和平台控制适配。QTS 确认继续按应用、账号和设备推进游标并幂等调度清理。带追踪的推送保留原发布上下文。

事件总线单批消费和周期轮询由 `mp-im::updates::event_bus::consumer` 提供。同步与异步入口都在批次处理结束后结算回执并读取积压。兼容网关向共享周期任务传入消费回调，关停时先停止接收新批次并等待在途结算，再关闭投递资源。

兼容 Updates 的同步和异步处理入口接收共享解码器交出的逐条 broker 回执。批处理以原到达位置保存回执归属，成功应用或死信保存成功后发送对应的 ACK。保存失败时保留该次投递的 broker 待确认状态。坏帧仍在解码阶段丢弃，原始读取调用仍在返回前确认。去重领取与随后写入的故障恢复继续跟踪。

`mp-im` 提供账号 PTS、设备 QTS、频道 PTS 和设备 SEQ 写入。兼容宿主在批处理前选择原内存状态或 Updates 仓储组合，并注入设备 SEQ 生产者与去重指标回调。设备 SEQ 在领取事件前校验必需的生产者，配置缺失会返回失败并保留原事件的重试资格。

原生 PostgreSQL 且计数器跟随存储时，账号 PTS、设备 QTS 和频道 PTS 使用共享事务。在迁移后的 schema 内按应用绑定租户。原事件 ID、水位和日志同时提交，提交前失败后可用原事件 ID 重投。宿主从同一仓储工厂取得事务入口，外部注入的组合沿用各自的仓储调用。

同一原生 PostgreSQL 配置下，设备 SEQ 的源事件去重、连续分配及所有队列行在一个应用租户事务内提交。同步入口也用该事务写入批次，实时通知在提交后发送。两个 PostgreSQL 适配器的每设备续拉、计数、区间删除和保留操作同时核对分区及应用。历史死信和发布失败后的在线补达由对应的恢复路径处理。

有源事件 ID 的原生设备批次事务失败时保存明确的死信标记。开启对应白名单后，自动重放调用同一批次事务，以该事件的去重结果判断是否已提交。其他批次的队列行和确认水位继续保留。原生后端不可用时按既有退避重试。

带源事件 ID 的设备批次在同一事务保存待发布区间。`mp-im` 工作器读取本批次仍有效的队列行，并持有该源记录的行锁直到发布结果确定。JetStream 等待发布回执，Core NATS 等待发送缓冲刷新到服务端。发布失败延后重试，确认后清除待发布字段并保留去重键。数据库和总线之间采用至少一次发布，同一位置的客户端处理沿用现有设备确认逻辑。

兼容内存状态按应用和账号分配 PTS 与账号 SEQ，同一范围保存差量队列。同步发起的写入、事件消费及差量读取都使用同一个应用 ID。省略应用的入口解析宿主默认值。旧 QTS 回退可提供设备位置，账号 PTS、SEQ 与队列仍按当前应用读取。

`mp-im::updates::read::UpdatesReader` 编排兼容 `getState`、账号差量和频道差量。嵌入方传入已校验的应用范围、内存状态或共享仓储，以及设备确认进度和未读回调。读取器使用消息覆盖步长判断空洞与分页，按设备已确认和已删除 QTS 推进续拉起点。兼容网关继续负责默认应用解析、调用指标和账号差量超长时的清理入队。

迁移后的 PostgreSQL 账号 PTS、设备 QTS 和频道 PTS 日志按应用绑定租户。查询在同一连接上为当次事务设置租户，并用应用 ID 和分区键筛选记录。已经固定租户的连接拒绝读取其他租户的分区。传统独立 PostgreSQL 表沿用分区键和应用范围。

兼容频道差量读水位前要求宿主确认当前应用下的频道存在且调用者为创建者或有效成员。缺少成员授权接线时拒绝请求，频道选择器中的应用与认证应用不一致时拒绝。PostgreSQL 频道与成员查询均在应用租户事务内执行，ScyllaDB 复用按应用筛选的仓储。

`mp-im::updates::rpc` 从认证连接确定读取范围，校验频道和账号差量请求并编码响应。兼容宿主注入默认应用、旧仓储、信封同步和计时回调，继续负责方法注册和存储装配。带 `from_state` 的账号差量只进入已协商的信封 v2 读取路径。

`mp-im::updates::write::account::AccountPtsWriter` 负责兼容账号写入。直接路径分配或复用已有 PTS、SEQ，写入仓储后返回完整投递载荷。兼容事件路径保留原有事件序号形状。需要立即可读的更新先落盘，再登记已有写入的事件 ID。宿主选择总线、传播追踪、发布事件并调度保留清理。消息事务提交后的投递继续使用宿主原有入口。

`mp-im::updates::write::channel_writer::ChannelUpdatesWriter` 校验并记录已分配位置的频道更新。应用和频道共同定位仓储及内存队列。兼容事件保留原始事件 ID 和 SEQ 元数据，宿主即时写入沿用原仓储行格式。内存直写使用预先分配的 PTS，消费端记录事件并单调推进本地频道 PTS。宿主负责总线和保留清理。

`mp-im::updates::write::qts_writer::DeviceQtsWriter` 构造兼容设备 QTS 写入和可选的在线通知。仓储直写沿用存储事件的完整元数据。兼容内存直写使用调用方已分配的位置。远端事件先写入应用、账号和设备范围内的队列，再单调推进该节点的同范围 QTS。宿主选择同步或异步路径，并负责通知发布及保留清理。

同步写入在 PostgreSQL 原生计数路径复用应用租户的日志事务。账号新分配的 PTS 和 SEQ 与日志一次提交。对于已提供位置的账号、设备和频道更新，由共享事务写入单调水位和日志。需要立即可读的账号删除更新在同一事务记录事件 ID。外部计数器仍由宿主选型，直接追加日志在适配器内绑定应用租户。

`mp-im` 持有设备上线补投、离线 TTL 和登出清理。宿主注入设备推送和队列指标。QTS 确认累积到已存储的最高水位，并按已删除水位判断是否仍需清理。RPC 与事件消费者使用同一任务 ID 和幂等入队契约。计数器或任务仓储故障会返回错误，使重试可补齐缺失任务。

`mp-im` 提供通用的协议推送桥，按应用、账号和设备选择连接，构造原 Wire2 更新包并回传设备 SEQ 的消息回执。宿主注入协议仓储、默认应用解析、在线状态覆盖范围和回执存储。WebSocket、Redis 转发与外推共用目标校验。设备 SEQ 需要明确的正数设备目标。通知携带队列设备标识时，派发目标须与之相同。

L1 投递器从共享 `DeliverySeqCounter` 原子预留整批序号后再写队列。四种计数后端按应用、账号和设备各自在一次原子更新内推进计数。缓存的持久租约也按批预留，并从实际提交的末尾计算范围。已有自定义计数器可沿用原接口，批次预留要求实际返回值连续。

共享推送桥按事件中的起止位置重建 L1 批次，只发送当前设备尚未确认的完整范围。协议包内的账号 SEQ 是 0。任一位置缺失时保留队列，等待恢复。

新注册的 Wire2 transport 回执保存实际载荷覆盖的 L1 首尾位置。确认该帧只清理其覆盖的设备队列记录。累计游标只通过与已确认前缀相接的回执推进。比如先确认 3–4，游标保留原值，1–2 仍可重放。历史映射缺少首位置时保留待发记录，由设备重放。明确传入累计位置的兼容入口沿用原有契约。

网关选择符合应用、账号和设备范围的连接并完成帧编码后，先登记 transport 回执，再交付首个套接字。回执仓储写入失败时保留设备队列供恢复。写入套接字报错后，已登记的回执沿用原过期时间，仍可处理已收到帧的连接发来的确认。

独立网关使用当前会话校验私聊 `messages.setTyping` 的应用和对端。输入更新走有界内存队列和 Redis Pub/Sub，使用零账号 SEQ。持久 PTS 消息优先使用本地消费和对端发布容量。

兼容网关的 `messages.setTyping` 由 `mp-im` 解码并生成私聊、群聊与频道输入状态。宿主注入分页成员查询，按频道成员状态筛选接收方，再把生成的实时更新交给 Updates。共享分发按仓储原始扫描数翻页，排除发送者并去重。

兼容网关为每个接收账号发布一条带应用范围的实时输入事件。各投递节点从当前正常连接选中该应用、该账号的在线设备，并排除请求来源设备。事件沿用总线通知形状，采用独立的实时类型承载可选的排除设备，无账号或设备差量序号。旧消费者将未知的实时类型作为可丢弃事件处理。

#### D1.1 独立网关与业务协议包

独立 IM 网关是由 `mp-im` 运行时组成的可执行产物和镜像。生产依赖图排除 `mp-server`，平台服务通过适配器提供 JWT 授权、租户与应用映射、证书和推送凭据。首个版本继续使用当前 PostgreSQL IM 迁移、Redis 集群和 Auth 签发接口。网关保持 8081、WSS 与现有就绪检查，`MP_ROLE=im` 在迁移期间继续可用。

独立入口启动和运行时使用同一 PostgreSQL 权限查询。PTS 表访问权限和登录切换 `ab_im_worker` 的资格均影响 `checks.im`。恢复授权后同一实例可以恢复就绪。

独立入口通过同一排空状态控制就绪探针和 WebSocket 升级。收到 SIGTERM 后两者返回 503，并保留已建立连接 5 秒处理在途帧。然后交由 HTTP 关停和运行时清理。预发独立清单使用 2 秒探测周期和 30 秒终止宽限期。

`mp_im::start` 管理可选的集群注册后再运行网关启动适配器。`mp_im::stop` 等待停止适配器并注销节点。启动错误、取消或停止错误均触发节点回收，重复停止共用同一次注销。PostgreSQL、平台身份、HTTP 服务及各自后台任务由宿主适配器注入。

独立镜像在 Linux 构建和验收。测试 Auth 在宿主机运行，网关用同一个镜像 ID 启动两个副本，以镜像默认的非 root 身份读取只读挂载的测试文件。真实 PostgreSQL 与 Redis 让换节点后的恢复、PTS 补齐和跨节点 P2P 通知经过生产可执行入口。验收成功后以相同镜像 ID 生成供后续发布的归档。

预发可通过 `KMS_BACKEND=vault` 使用 Vault Transit。平台写入的宿主推送凭据和独立网关读取的凭据使用同一个 `vault:<key>` 引用，Vault 密钥及版本由 Vault 保存。KMS 验证绑定引用的附加认证数据，使用 HTTPS 并禁止重定向。独立网关只需该推送密钥的解密权限，设备令牌 KV 密钥与 Transit 权限分别配置。Auth 设备证书签名以 `vault:<key>#<version>` 固定 Ed25519 公钥版本，启动时读取公钥，每次签发请求同一版本。 [Vault Transit 接口](https://developer.hashicorp.com/vault/api-docs/secret/transit)

现有 `proto/api.proto`、`proto/types.proto`、`proto/base.proto` 和 `proto/message_envelope.proto` 属于 `im.protocol`。`base.proto` 包含历史 IM 消息框架，Wire2 通用帧、握手、认证和流式响应规则由 `src/wire2` 提供。

首个小程序 Wire2 业务方法加入时，在 `proto/miniapp/v1/` 增加 `api.proto` 和 `types.proto`，采用 `mp.miniapp.v1` package。生成独立 Rust 模块和描述符。两个业务包分别拥有请求、响应与实体；同一 Wire2 网关分发的 ID 在现有方法清单内保持唯一。旧 IM 路径、全限定名、方法号与字段编号保持兼容。

小程序业务规则放在独立 `mp-miniapp` 库。发布快照、清单可见性、灰度选版与启动许可先迁入 `distribution`，复用 `mp-dist` 的分桶规则。平台宿主处理认证、快照读取、票据签发和 HTTP 错误映射。后续把平台宿主装配作为上层入口，支持其他项目独立复用通用服务和 IM 接口。 [业务库接入](../../../docs/detailed-design/services/mp-miniapp.md#21-分发规则的独立接入)

可迁移源码组合为 `mp-server`、`mp-im`、`mp-im-protocol` 与所需公共依赖和迁移。平台装配依赖 `mp-miniapp`，业务库独立测试。小程序 SDK 授权码、令牌兑换及刷新由平台构建的 `miniapp-sdk-oauth` 装配。应用、宿主绑定和账号同意的 PostgreSQL 策略，以及签发、兑换、刷新和重放处置由 `mp-miniapp` 提供。宿主选择原有 Auth 租户事务，复核设备会话，在同一事务写入 outbox 并映射 HTTP 错误。迁移构建保留设备会话和 IM 凭据入口。IM 凭据交换继续绑定租户、账号、宿主及设备。 [宿主依赖边界](../../../docs/detailed-design/services/mp-server.md#postgresql-im-源码迁移)

`mp-server` 的 `miniapp-distribution` feature 控制清单、清单令牌轮换、启动检查、发布快照仓储及缓存、SDK 事件上报。默认平台构建开启它。`diesel-backend,im` 可独立选择 PostgreSQL、IM、设备注册和凭据装配。两种构建共用 API 目录，各自只注册已启用的路由。设备注册保留首次清单令牌。启用分发时，`mp-miniapp` 校验 SDK 事件，PostgreSQL 宿主执行原有限流和写入事务。

启动票据的格式、24 小时期效和摘要校验由 `mp-miniapp` 提供。启用分发时，宿主在原租户事务内复核设备与宿主状态，并持久化票据摘要。设备注册签发首次清单令牌。保留共用的凭据清理 worker，以处理历史启动票据及仍会签发的清单令牌。

源码交付以已提交版本生成独立 Cargo workspace。导出器选择服务宿主、IM、协议、运行时公共库、迁移 CLI 和构建契约。导出清单排除小程序分发库和 SDK，锁文件由 Cargo 基于源锁更新。复用 Cargo 目标目录时，缓存的迁移嵌入清单在编译包时按当前清单目录解析 SQL、锁文件和 RLS 契约。运行合同从导出目录验收 `core,im` 迁移、平台凭据和双独立网关 WSS。 [源码迁移](../../../docs/detailed-design/services/mp-server.md#postgresql-im-源码迁移)

同一运行合同接入两个已绑定的 SDK 实例。平台夹具处理启动、设备和 SDK 授权，把 IM 凭据交换交给包内 Auth。独立 WSS 网关处理 `AppSession.im()` 的在线互发和离线补齐。 [双宿主检查](../../../docs/detailed-design/ops/deployment.md#33-双宿主-im-收发与重连验收)

独立与兼容入口共用 `mp-im` 的对等端处理器、PostgreSQL 仓储和证书授权。对等端授权使用已认证的 Wire2 租户、宿主、账号和设备，调用平台授予的宿主映射、证书验签公钥与当前状态查询。注册事务同时持久化端点和用于通话授权的证明。

离线邮箱处理器、PostgreSQL 仓储以及过期批量删除均由 `mp-im` 提供。独立网关只清理其配置的租户和宿主，在受限事务内处理；平台 worker 以原有租约运行。两个入口的清理都会跳过其他事务持有行锁的条目。

通话状态 PostgreSQL 仓储和设备转发迁入 `mp-im`。独立与兼容入口复用同一 Redis 回执格式、目的设备检查和信令期限。持久终态与邮箱写入共用事务。独立状态清理受网关配置的租户和宿主范围约束。网关和平台租约 worker 共用 PostgreSQL 批量删除。网关每次处理最多 1,000 条到期记录，按更新时间选择并跳过已有行锁。

两种网关复用 `P2pCallCleanupScopes` 处理清理开关、显式列表和宿主范围。独立网关只接受已配置宿主，显式列表过滤后为空时跳过清理。兼容入口将动态负数租户映射交给共享解析器，按配置与本地应用推断范围。

P2P 证书复核、精确版本失效和事件编码由 `mp-im` 提供。独立网关在配置的租户与宿主内执行清理，事务内切换到 `ab_im_worker`。删除和事件写入共同提交，各节点按认证连接的宿主读取事件。独立网关对近期记录去重回扫，覆盖并行事务的乱序提交。

### D2. 服务端 P2P 归入 feature `im`，不新增服务端 `p2p` feature
- 做法：`messaging/p2p_{peer,call,mailbox}_handlers.rs` 与 `p2p/` 保留并移入 `mp-im/src/p2p`，随 `im` 编译；删除上游 `[[test]] required-features=["p2p"]`，改为 `required-features=["im"]`。
- 理由：`ids-time-config.md` §4 的 `mp-server` feature 清单没有 `p2p`；P2P 信令依赖 IM 协议连接，单独 feature 没有意义。
- 与 `backend-copy-plan.md` §2.5 / §5 / §6“删除 p2p”不一致：F 决策“agent-base 代码全部迁移、P2P 运行态可用”优先，按 ADR 处理（见任务 1.3）。

### D3. P2P 表迁入 `ab_im` 并补租户列
- 做法：新迁移（0100+ 段，`ab_im_p2p`）在 `ab_im` 下建 `p2p_peers`、`p2p_mailbox_items`（结构取自上游 `2026-05-23-000001`、`2026-05-25-000001`），加 `tenant_id uuid NOT NULL`、`BEFORE INSERT` 触发器 `ab_im.derive_tenant_id()`、RLS 策略沿用 `ab_im_rls` 模板；`DieselP2pPeerStore` / 邮箱 diesel 实现改表名并在 `TenantTx::run_for_app` 内执行。
- `0105_ab_im_p2p` 为 `(tenant_id, app_id)` 添加宿主映射外键。已有旧表时，只迁入能匹配宿主映射的数据。邮箱批量写入在一个事务中完成，每组按 app 设置租户；全局过期清理使用现有 `ab_im_worker`。
- 备选：恢复 public schema 原表并登记 `rls-exempt.json`——拒绝，P2P 数据是租户数据，豁免会违反 `db/schema.md` §12；放 `mp_im`——拒绝，上游 SQL 全部按 `ab_im` 写，换 schema 改动面大。
- 属于 schema 契约增量，随 D2 同一份 ADR。

### D4. IM 凭据：两种调用方认证、JWT 协议 token
- 认证：`Authorization: Device mpdv_…`（已绑定用户的设备会话，F 的主路径）或 `Bearer mpat_`（scope 含 `im.session`，MVP3 起小程序路径）。该路径与响应字段已由 ADR-0001 登记进 catalog §7，证书字段见 ADR-0003。
- Bearer 请求通过 `X-Device-Session` 同时提交当前 `mpdv_`。Access token 与设备会话必须属于同一租户和终端账号，小程序须已获准在该设备所属宿主运行。已登记设备密钥仍须为独立的 Noise 公钥签名。0129 将访问令牌与设备会话各自的不透明引用写入 JWT。网关复核两份授权，JWT 的有效期受访问令牌、关联 refresh 族、设备会话和宿主会话中最早到期的一项约束。
- 响应包含 `protocol_token`、`expires_in`、`im_app_id`、`im_user_id`、`im_device_id`、`endpoint`、`wire_major`、`server_static_key`。启用 P2P 时按 ADR-0003 返回 `device_certificate`。IM JWT 使用独立的 `JWT_SECRET_IM`（KMS 信封），`aud=mp-im`，默认有效期 900 秒并受设备会话和宿主会话的过期时间约束。每次签发使用不同的 `jti`，同一底层设备会话复用其不透明 `auth_session_id`。
- 设备换凭据时，已登记的 Ed25519 密钥对独立的 X25519 Noise 公钥签名。签名输入绑定本次 `mpdv_`，签发时将 Noise 公钥摘要写入 JWT。网关核对握手静态公钥、宿主应用范围和当前授权，协议设备号继续使用 D5 规则。同一连接重认证沿用底层授权引用及原公钥。
- `PlatformSessionAuthenticator` 通过 JWT 的 `auth_session_id` 定位 `mp_auth.device_session` 或 `access_token`。首连、重认证和恢复都检查实时授权，认证存储不可达返回 `UNAVAILABLE` 并建议 1000ms 后重试。平台设备 JWT 使用独立的签名密钥和 `mp-im+jwt` 类型。
- 配置预期 WSS 地址的宿主 SDK 在应用 IM 首连、重连和续期前检查 Auth 返回的地址。双宿主 G4 探针将部署声明的地址传入两个 SDK，并在成功回执中记录验证后的地址。省略地址的旧输入沿用 Auth 提供的网关。
- 启用 `JWT_SECRET_IM` 的网关使用平台认证器验证两种平台凭据，旧 JWT 与旧持久化会话均被拒绝。首连遇到凭据拒绝时先发送 Wire2 状态，再关闭 WebSocket。存储故障和恢复失败仍按 Wire2 的重试规则处理。
- 备选：保留上游 `auth.login` 并在 SDK 内代填账号——拒绝，违背“最终平台身份”决策并留下第二套账号。

### D5. IM 标识派生
- `im_user_id`：复用协议 ID 分配器表，用全局平台用户计数器分配。首次请求校验有效租户与 `mp_auth.mp_user`，同一用户的并发请求串行后复用 `mp_im.user_map` 的已提交映射。已有协议 ID 保持稳定。
- 按应用分配的兼容协议 ID 由 `mp-im::protocol::id_allocator` 管理。宿主注入 PostgreSQL 连接池或已选定 keyspace 的 ScyllaDB 会话。两个后端共用 ID 范围，并在条件更新成功后返回 ID。平台 Auth 通过既有租户事务及 `mp_im.allocate_protocol_user` 分配平台用户 ID。
- 2026-11-27 确认 IM 资料按需读取 `mp_auth.mp_user`。沿用 ADR-0007 的核心账号表布局。兼容与独立入口共用限界查询，通过当前会话的租户和宿主读取平台展示昵称。独立入口对不可见主体返回 404。
- `im_device_id` 按 ADR-0001 使用 `HMAC-SHA256(tenant_key, "imdev\0" ‖ device_key.id)`。UUID 使用 16 字节网络序，取 MAC 前 8 字节按大端解释，清最高位，为 0 时取 1。凭据服务通过 f3 的 `TenantKeyService` 获取已认证设备所属租户的 32 字节密钥。
- 现有设备表的可空 `device_key_id` 标记平台来源。同一 UUID 重复登记读取原绑定，兼容初期已登记的设备 ID。空占位或其他来源占用派生 ID 时拒绝写入。删除平台设备密钥会清除来源字段，保留协议 ID 占位。
- 备选：新增 `mp_im.device_map` 表——拒绝，增加 schema 契约改动；碰撞概率在单 app 内可忽略，且 `ab_im.device_ids` 主键冲突时启用失败关闭并告警。

### D6. 宿主 App 启用 IM 走显式开通
- `ab_im.tenant_app_id_mappings(tenant_id, app_id, ab_app_id = host_app.id, environment)` 只由 `mp-server im enable-host <host_ref> --env <environment>` 子命令与 `mp-server seed sample-app --with-im` 写入；`oauth.im.credentials` 遇到未映射宿主返回 3800 `host_not_enabled`（`mp-im.md` §11）。
- 操作命令按 `host_ref` 锁定有效宿主，再以 `ab_im_app` 角色和对应租户范围写映射。同一宿主及环境复用已分配的 ID。新 ID 来自 IM 专用序列，并跳过已被旧映射占用的号码。`sandbox` 和 `production` 独立开通。
- 备选：首次换凭据时自动开通——拒绝，会绕过 MVP5 的套餐 `im_tier` 门控。控制台开通入口在 MVP5 随 catalog 增补。

### D7. 集群与节点总线以 Redis 为默认
- `ClusterRuntime` 使用 `RedisClusterRegistry`（键 `mp:im:cluster:{nodes,shards}`，经 `REDIS_KEY_PREFIX` 改写），跨实例投递默认使用 Redis pub/sub。IM 的更新总线连上 NATS 后通过 NATS 广播，NATS 共享消费组由 Redis 把消息补发到同组节点。实际适配器初始化失败并回落 Basu 时仍使用原 Redis 跨实例投递。实时投递缺失时客户端按 `pts` 补差（`mp-im.md` §11）。
- Redis 转发复用 `CacheKeyspace` 下的 `mp:im:cluster:push`。已有事件消费者把同一 `PushNotification` 交给本机桥接和有界的异步发送队列。订阅端跳过来源节点，仅调用本机 WebSocket 桥接。连接失败时本机投递继续，协议节点停止时取消转发任务。
- Redis 同伴投递的连接、订阅和任务生命周期由 `mp-im` 管理。平台传入运行时注册表、CacheClient、本地推送和 P2P 回调。显式停机会停止 Redis 收发并等待已开始的本机投递结束，再清理协议连接。
- 协议周期任务由 `mp-im` 持有取消信号和任务句柄。兼容宿主为每轮启动注入连接监控及 Updates 批次，串行执行启动和停机。停机先停止取新批次，等待已开始的批次结束，再关闭 Redis 投递并清理连接。
- Redis 路径下，外推先核对设备端点，再按协议应用和账号查询节点在线设备。发起节点以共享注册表为准，收齐仍可能持有连接的节点响应后合并设备集合。确认离线后才选择推送端点。注册表读取失败或一秒内缺少响应时，本次外推暂不发送，消息仍可通过 WebSocket 或补差取得。
- 兼容网关把首次供应商派发交给 `mp-im`。宿主注入已解析的设备目标和令牌失效操作。共享派发器复核应用、账号、设备及已验证的租户，再执行在线过滤、去重、发送和失败记录。设备目标的旧版广播语义、端点版本及重试键继续兼容。
- `mp-im::push::event_delivery` 封装通知策略和首推准备。旧版通知沿用事件标识或由消息标识与 PTS 派生原去重键。v2 私聊按已提交的收件人 PTS 回查未读状态与设备范围，再送入共享派发器。宿主保留 WebSocket 投递观察、供应商注入与异步任务调度。
- 独立网关收到停机信号并关闭 HTTP 监听后，首次外推任务停止接收新队列事件，处理已经接收的事件并写回供应商结果。处理期间保留 Redis 在线查询和集群登记，等待时间沿用后台任务停机上限。
- 独立网关接收本机提交的消息以执行离线初推和配置中的重试。Basu 或共享 broker 的选择控制设备端点 outbox 结算。独立网关的本机消息与 Redis 投递采用相同的初推路径。
- Updates 消费者使用共享批次解码和确认顺序。空闲超时后保留订阅，流明确结束时保存已读取的批次并释放该订阅，下轮按原主题和消费组重新订阅。发布方共用 MessagePack 载荷与分区键计算。普通发布按调用方的 Tokio 上下文异步调度或同步返回，持久 outbox 等待发送确认。兼容宿主负责 broker 连接和指标。
- 兼容重试由 `mp-im` 按已有租约领取并条件写回，使用首次派发的地址解析及失效接口。每次重试复核精确到设备的原任务范围和供应商。任务已记录端点版本时，重试只使用该端点，不回退到无法验证版本的历史令牌。宿主提供仓储、在线状态和指标。
- 兼容推送重试复用共享定时任务。停机信号优先于下一次轮询，并在每次领取前检查。已领取的任务继续完成供应商调用和条件写回。宿主等待重试任务退出后关闭 Redis 投递。等待被取消时，宿主持有同一任务句柄供后续停机调用继续等待。
- 兼容网关通过 `mp-im` 托管设备令牌端点 outbox 轮询。停机等待已领取的批次发布并完成租约写回。后端仓储、授权复核和选用的 broker 由宿主注入。
- 死信重放与 Updates 清理也通过共享定时任务执行。同步仓储操作在阻塞池运行，宿主关闭时等待已经领取的任务写回。停机信号在领取前复核，清理阶段之间也检查信号。先回收两项任务，再关闭 Redis 投递。
- 会话撤销、策略事件、自然过期、ScyllaDB 修复及审核 outbox 通过共享 `BackgroundWorkers` 保有每轮的派发句柄。五个循环优先处理已有的停机信号。兼容网关等待当前批次完成后关闭 Redis；停机等待取消时，未完成的句柄仍可由同一次生命周期继续回收。
- 兼容宿主保留 P2P 通话清理和对等端吊销投递的后端适配，在每轮启动重新订阅停机信号并登记到 `BackgroundWorkers`。先收到停机信号时跳过新的应用范围读取和批次，已开始的批次继续等待完成。
- 在线平台授权复查和可选 Redis 唤醒监听归同一个共享任务管理。独立宿主调用 `PlatformRevocations::shutdown`，兼容宿主转发停机广播并等待同一任务。两种入口都在连接回收前结束监听及授权批次。
- Redis 不可达时，`redis` 检查报告 `degraded` 并保持就绪（`mp-server.md` §9）。节点可以读取本机注册视图。共享成员视图返回不可用，外推暂停对离线的判断，跨实例消息可经 PTS 补差。Redis 恢复后，由原节点的心跳重新建立连接与共享登记。分片仅在共享映射为空时初始化，已有分片归属继续以 Redis 为准。停止的节点停止登记。
- ScyllaDB Updates 工厂让后端持有独立驱动 runtime。协议服务在 Tokio 中初始化时，会话与后续同步存储调用复用该驱动 runtime。后端克隆共享驱动生命周期，最后一个引用释放时异步关闭运行时。
- 备选：强制 NATS——拒绝，F 起 Redis 已是必选组件，NATS 为可选（`ops/deployment.md` §7）。

### D8. 撤销联动
- F3 撤销事务写入 `revocation_job`。现有 OAuth worker 从 PostgreSQL 接收通知，确认任务已提交并完成后向部署命名空间的 `mp:im:revoke` 发布回执。每个 IM 实例订阅该频道，并每 30 秒执行一次兜底扫描。
- 撤销 worker 每次轮询在专用 `LISTEN` 连接上完成一次数据库往返，再读取待处理通知。只转发数据库中状态为 `done` 且原因在允许范围内的回执。
- IM 实例按租户批量复核本机平台连接，复用首连和恢复时的 PostgreSQL 授权函数。检查包含设备会话以及 Bearer 签发时绑定的用户令牌。Redis 回执只触发查询，连接撤销以数据库为准。确认失效后，实例在连接的加密发送队列写入 `SESSION(REVOKED)`，接着执行 WebSocket 策略关闭。宿主会话撤销后的连接关闭目标为 60 秒内。
- 备选：只依赖 15 分钟 token 过期——拒绝，不满足 60s。

### D9. 推送
- 凭据来源：`push/provider.rs` 增加 `CredentialSource` trait，实现从 `mp_identity.push_credential` 读取并经 KMS 解密，按 `(host_app_id, provider, revision)` 缓存 5 分钟；revision 变化即失效。
- PostgreSQL 设备令牌换绑按租户、宿主、设备、通道与环境串行。事务同时保存新端点、移除旧端点对本设备的关系及写入失效事件。其他设备保留原关系。
- PostgreSQL 和 ScyllaDB 的端点仓储位于 `mp-im/push`。两个实现均可直接接入共享登记服务及 outbox 派发器。兼容宿主的仓储只适配原有接口及错误类型。ScyllaDB 设备槽位及引用版本 CQL 随 `mp-im/scylla/migrations` 分发，宿主初始化时与其 CQL 按原版本顺序应用。
- ScyllaDB 最后一个账号解绑时，在物理令牌分区内原子保存退役版本和失效事件。重建端点比较退役版本，历史数据从同分区最大的失效事件版本初始化。跨令牌换绑先在设备槽位持久化候选，完成物理分区写入后通过一次条件更新发布当前令牌。投递读取该引用并复核账号关系。换绑在发布时记录旧哈希和各自的失效事件 ID，后续登记可继续清理。清理比较刚读取的槽位版本与物理端点版本，避免删掉已重新登记的关系。
- ScyllaDB 删除批次把旧密钥版本写入失效事件。槽位恢复能从同一事件重放密钥引用清理。索引写入与删除比较物理端点版本，旧格式的无版本索引清理前复核物理端点实际使用的密钥。
- ScyllaDB Wire2 验收装配使用原生租户映射、会话授权和端点仓储。000038 的设备视图只投影会话坐标。读取设备分区后逐一复核精确会话和授权策略。所有已知节点完成视图回填后，才签发设备所有者证明。
- 2026-11-27 用户确认平台设备令牌 RPC 按 PostgreSQL 和可选 ScyllaDB 两种受支持后端验收。验收记录与两个 SDK 运行时都通过后公开注册这两个方法。上游清单中的六库历史证据继续归档在原范围。
- APNs 和 FCM 复用上游实现。2026-11-27 用户确认 Harmony 面向 NEXT/5.x。`push/harmony.rs` 调用 Push Kit v3，以宿主服务账号的 RSA 私钥签发 PS256 JWT。JWT 有效期 3600 秒并缓存至到期前 5 分钟。HTTP 401 或 JWT 过期时刷新一次，单个设备令牌失效走既有清理路径。 [华为 Push Kit 签名规范](https://developer.huawei.com/consumer/en/doc/harmonyos-guides/push-jwt-token/)
- 载荷：`{type:"im", session_ref, unread}`，不带正文（隐私默认值，正文预览是 MVP5 产品选项）。
- 2026-11-27 用户确认普通 PLAIN V2 私聊使用独立 `conv_…` 引用，经 `session_ref` 下发。引用来自会话 UUID，首次发送和重试按已提交的账号 PTS 读取未读数。客服和通知会话的 `mp_ses_…` 格式见服务设计 §3。
- 通知点击路径使用已认证的 Wire2 连接。完成同步基线后，`messages.getPeerDialogs` 以独立的 `session_ref` 选择单个普通私聊，按当前租户、宿主和账号限制结果。Rust SDK 返回可直接导航的 `DialogId`。
- NATS 集群共用 Redis 在线视图，并按消息事件与推送端点原子领取首次供应商调用。领取记录保留七天。
- 独立网关为同一条私聊同时派发最多 4 个已核验的离线端点，进程内首次派发最多 16 路。每个端点独立结算，供应商暂时失败沿用带端点版本的持久重试。
- 首次派发任务以当前租约持久记录已结算的设备和端点版本。部分失败或租约交接时，从未结算的当前端点继续。供应商接受请求到数据库提交结算之间的故障仍可导致重复通知。
- 外推重试复用首次投递的设备在线视图。已重新在线的端点结束重试。在线视图未确认时，本轮沿用有限次数的指数退避。
- `tenant.host_apps.push_credentials.put/delete` 的路由归属 `mp-identity`（`mp-server.md` §12），f3 未包含，由 BE3 在本 change 中实现于 `mp-identity` crate；`mp-im` 只读该表。

### D10. 上游独立账号入口的处理
- 网关从 `MethodRegistry` 移除 27 个独立账号凭据方法，包括注册、登录、验证码、passkey、Web token、bot 导入及旧令牌续期。Wire2 在认证检查前为这些方法返回 `METHOD_NOT_SUPPORTED`。协议编号保留，退役项写入 RPC 清单快照。`auth.logout` 和 `auth.logOut` 继续使用已认证的会话范围。`auth.exportAuthorization` 与 `auth.resetAuthorizations` 沿用现有账号安全拒绝行为。
- 超出 D9 范围的 `channel_*`、`matchmaking_*`、`feed_handlers`、`bot_assistant_handlers`、`contacts_users_handlers`、`*stickers_handlers`、`saved_gifs_handlers`、`legacy_secret_chat_handlers`、`e2ee_handlers` 按 `mp-im.md` §2 删除或 `cfg(any())`；代码迁移完整性以 git 历史为准。
- 独立和兼容网关共用退役 Wire2 方法表。匹配的七个方法和助手的两个方法保留原协议编号，并在认证检查前返回 `METHOD_NOT_SUPPORTED`。移除匹配 HTTP 路由及 Diesel 编译占位，历史 Scylla JSON 快照保留退役字段。
- 旧 E2EE 预密钥和秘密聊天处理器的 13 个方法也使用该退役表。平台认证后的 Wire2 传输加密和证书 P2P 保持独立实现，历史追踪仍可查询。
- 旧机器人、贴纸、GIF 和通用消息路由中的贴纸专用方法共 55 个，沿用共享退役策略。平台小程序机器人经客服和通知业务入口发送。通用消息路由继续提供表情、反应、草稿和对端设置。
- 旧联系人和资料占位方法共 27 个，连同四个 Feed 方法纳入共享退役表。移除九条 Feed HTTP 路由及 PostgreSQL、Scylla 写入仓储。发送媒体和相册在分配 message ID、写消息及更新前拒绝旧 Feed 类型。历史数据随原迁移和快照保留。平台资料读取仍按宿主授权。
- 旧频道与论坛的 69 个 RPC 纳入共享退役表。发现与推荐 HTTP 路由及 11 个控制台菜单种子退役。通用消息读取、写入和补差仍使用现行仓储及鉴权。
- 从兼容宿主移除退役的机器人账号、联系人申请、入群申请及论坛仓储、工厂和观测包装。历史 SQL 与 CQL 迁移保留。Scylla 共享快照以原始 JSON 往返保存旧入群申请和论坛数据，新建快照保留旧版本读取所需的空字段和计数器默认值。
- 通用消息鉴权使用 `mp_im::routing::topic::ChannelTopic` 解析 `channel:<app_id>:<channel_id>`。PostgreSQL 联系人仓储，以及 ScyllaDB 的联系人、群聊和频道仓储仍支撑消息权限、读写与补差，按本设计 Risks 的依赖例外保留。
- RPC 清单由共享退役表及协议枚举生成完整退役视图。兼容网关会话 RPC 按当前平台来源核对证据，历史上游数据保留归档。固定 204 项的总体退出门禁沿用原判定。
- 控制台停止同步已退役功能的种子。菜单树和菜单策略同步按完整路径排除旧功能及其子树，现有记录继续由菜单管理查询。
- 按平台架构决策 D7 退役上游独立账号计费域。移除兼容网关旧计费服务、启动持久化和用量计数，继续使用平台认证、文件输入校验、消息仓储及 P2P 邮箱配额。旧上线校验接受省略计费配置。

### D11. P2P 证书认证接入
- 注册：`p2p.peerRegister` 请求增加 `device_cert` 与 `endpoint_sig`（设备私钥对 `endpoint_id` 的签名），服务端调用 f3 的证书状态查询；信令转发前对双方证书查询状态（f3 契约要求）。
- 沿用协议方法号 800001 及原字段编号 1、2。`device_cert` 使用 f3 的 base64url 证书原文并占用字段 3。`endpoint_sig` 是设备私钥对请求中 `endpoint_id` 的原始 UTF-8 字节生成的 64 字节 Ed25519 签名，占用字段 4。
- PostgreSQL 注册使用网关认证后的租户、app、账号和设备号，解析现有 `tenant_app_id_mappings`、`user_map` 与 `device_ids` 绑定。随后以现行公钥检查证书、设备端点签名及 f3 在线状态，验证全部通过才写入。同一个公钥查询同时供 JWKS 使用。IM 角色通过限定函数获取绑定、公钥与状态。
- 注册、列表和端点查询先读取当前租户与宿主的 P2P 策略。策略拒绝直接返回 `PERMISSION_DENIED`，该判断每次请求读取，包括证书状态仍在缓存的情况。
- 列表支持省略已有账号筛选字段，由当前连接的 app 确定查找范围。列表项的 `same_user` 使用 `P2pDevicePeer` 字段 7。端点查询结果的对应标记使用 `P2pPeerGetEndpointResponse` 字段 4。两处均根据已认证账号计算。
- 直连：SDK 侧在 iroh 连接建立后先交换证书与挑战签名（ALPN `mp-p2p/1` 首帧），校验通过才进入业务流；服务端不参与直连数据面。
- 中继：默认使用 iroh 公共中继，F 结束前评估自建（`01-review-and-readiness.md` §5“iroh 中继是否自建”）。

### D12. 测试移植清单（24 个）
- IM（5）：`im_alignment_repository_postgres_contract_test`、`im_message_visibility_scylla_contract_test`、`im_send_atomic_postgres_test`、`im_send_media_channel_postgres_test`、`im_tenant_scope_postgres_contract_test`。
- updates（7）：`updates_async_difference_test`、`updates_postgres_migration_contract_test`、`updates_postgres_runtime_test`、`updates_redis_seq_queue_lifecycle_test`、`updates_scylla_runtime_test`、`updates_shared_mq_two_node_test`、`updates_store_parity_contract_test`。
- 推送（3）：`push_bridge_delivery_test`、`push_observability_runtime_test`、`external_push_native_repository_contract_test`。
- 设备 token（7）：`admin_device_token_repository_contract_test`、`device_token_endpoint_{outbox_postgres_nats,repository_factory,repository_postgres,repository_scylla,sql_schema}_contract_test`、`device_token_repository_factory_contract_test`。
- 其他（2）：`messages_received_queue_handler_test`、`dialog_repository_postgres_contract_test`。
- 另外移植：P2P 8 个（`p2p_call_handler_test`、`p2p_mailbox_{handler,memory,postgres,quota_cleanup,schema_contract}_test`、`p2p_peer_{handler,memory}_test`），以及 `authorization_policy_*`、`protocol_*`、`rpc_stub_inventory_contract_test`、`file_v5_protocol_rpc_test`、`moderation_report_outbox_postgres_nats_two_node_contract_test`。`*_scylla_*` 在 `im,scylla-backend` 组合 job 跑；`*_nats_*` 加 `mq-nats`。

### D13. 消息信封 v2 分阶段接入

- 设计来源为 zymi-windows `6e3c868` 中的 `docs/zymi-web-cloud/message-envelope.html`、`envelope-server-design.html` 和 `envelope-client-design.html`。wire 字段取自 `a352bf1`，设备同步的参考实现始于 `8c416d5`。
- 协议先追加 `820001`–`820003` 和 `UkUpdate.kind` 的 `860`–`864`。新信封中的 `pts`、`seq`、`qts`、`conv_seq` 为 64 位。旧方法号与旧更新字段在并行期保持原样。复用 wire2 Noise。
- 先落设备 `qts`、账号 `seq` 和同步游标，再接 `getState` 首次同步与增量接续。同步读写使用当前 `ab_im` 和平台身份映射。宿主、用户和设备标识从认证会话派生，设备收件箱按租户与设备隔离。
- 迁移 `0101_im_envelope_sync` 按现有 `ab_im` 角色与 `ab.tenant_id` 策略建六张表，分别存登录基线、设备游标、收件箱载荷及队列、账号游标及状态条目。租户与协议 app 的组合引用现有映射。登录基线用平台授予的会话 UUID 区分同设备的不同登录，首次同步时只能写一次。数据库限制游标回退和超前确认。
- 首次同步仓储在同一租户事务读取账号 `pts`、`seq` 和设备 `acked_qts`，并幂等写入授权会话的基线。`pts` 复用 `pts_counters` 的账号分区键，包含经过租户映射验证的 app ID 和认证用户 ID。三个位置都保留 64 位精度。重连从设备已经确认的位置继续读取待确认条目。同账号的其他设备共享 `pts` 和 `seq`，按各自的 `acked_qts` 起步。
- `UpdatesGetStateResponse` 的字段 2 `sync_state` 复用 64 位 `SyncState`。保留同一方法号和字段 1 `result`。未协商信封 v2 的连接省略字段 2，沿用现有响应字节。
- `updates.getState` 根据已认证连接的 `im.envelope.v2` 协商结果读取首次同步仓储。读取成功后设置 `has_im_state` 并返回 `sync_state`。租户、宿主、账号、设备和授权会话全部来自服务器绑定的 RPC 上下文。
- `updates.getDifference` 请求字段 9 `from_state` 携带 64 位起始位置，响应字段 2 `sync_state` 携带本页覆盖的位置。两处均复用 `SyncState`，既有差量字段保持原编号及类型。已协商的连接通过正式 RPC 使用三队列快照。未协商连接带 `from_state` 返回 501，未带 `from_state` 的请求继续走历史路径。
- 账号 PTS 差量在同一 PostgreSQL 快照读取账号分区的队列头及边界内的 `limit + 1` 条记录，校验租户、宿主和账号。客户端位置领先返回 `SYNC_POSITION_AHEAD`。超过最大间隔或持久记录无法连续覆盖至下一页或队列头时要求快照。
- 三条队列共用只读 `REPEATABLE READ` 快照和租户范围。先核对授权基线，再按 PTS、SEQ、QTS 顺序判定超前。SEQ 低于保留位置时直接要求快照。恢复位置使用设备的 `acked_qts`。正常页独立计算各队列覆盖位置，任一队列还有数据时继续分页。
- 差量响应成功入队后，wire2 用 64 位 `sync_state.qts` 推进本认证主连接的已投递位置。相同设备的其他连接持有独立位置。快照响应按同一单调规则处理。
- v2 差量请求先校验位置与上限，再原子占用当前认证连接的差量槽。重叠请求在 PostgreSQL 查询前返回 `409 SYNC_DIFFERENCE_IN_PROGRESS`。同设备的其他连接各自持有差量槽，处理器退出时释放。
- v2 `getState`、`getDifference` 成功后按登录键刷新 `last_seen_at`，同一授权每小时最多写一次。差量读取使用原只读事务，活跃时间刷新另开事务，失败记脱敏日志并保留已有同步结果。
- 会话活跃记录沿用补充设计 §6.6 的授权隔离。凭证认证成功后按租户、宿主、协议账号、设备和授权 UUID 插入缺少的行，已有行保留创建、基线和最近活跃时间。连接首次从 `Pending` 成为 `Normal` 时按一小时阈值刷新本次授权，媒体连接和仅恢复的连接没有此写入。节点定期扫描可推送主连接，按授权键去重并按一天阈值刷新。节点内任务随协议服务器停止。
- 在线扫描以本机协议注册表为准，节点启动满一小时后执行首轮。每个租户及宿主的批次上限为 500，数据库在更新谓词中检查一天阈值。节点在关闭信号后结束当前批次并回收任务。
- 协商 v2 的新连接独立持有关闭的实时推送闸门。`getState` 在读取位置前打开闸门。`getDifference` 先检查当前授权的基线，再打开闸门并开始读取差量的 PostgreSQL 快照。这样闸门关闭时已提交的条目可进入快照，随后提交的条目可走实时投递。独立连接、设备和宿主广播共用同一投递判断。
- 生产推送桥使用事件的 `app_id` 选择在线连接。账号广播和设备定向推送同时匹配宿主与账号，定向推送还匹配设备号。同一宿主同一设备的合格连接继续共享投递 `msg_id`。旧事件的非正数宿主标识解析为配置中的默认宿主。
- 已协商 v2 的 WebSocket 在认证后保持 `Pending`。第一个合法非文件 RPC 选择 `Normal`，携带 `invokeWithoutUpdates` 的文件 RPC 选择 `FileTransferOnly`。角色从 `Pending` 的选择在注册表锁内完成。普通与流式 RPC 都将最终角色同步给连接管理器。
- 同节点恢复令牌保存脱离时的 v2 角色和实时闸门。已同步的主连接恢复为可推送并重放未确认的 wire2 帧，媒体连接保留原角色，其余 v2 连接从 `Pending` 开始。每个新连接的 QTS 已投递位置从空值开始，服务端持久化确认位置沿用设备现有进度。恢复令牌绑定连接协商的 v2 模式。
- 跨节点恢复沿用补充设计 §6.7 的 PostgreSQL 共享仓储。配置 IM PostgreSQL 的节点在 v2 连接脱离时将会话交给共享仓储，由令牌哈希、握手应用引用及设备静态公钥哈希定位。窄权限函数原子取走一条匹配记录，解封身份前仍走既有授权重验。共享写入结果不确定时，客户端走凭证认证，避免内存副本与数据库副本各自兑现一次。已过期条目由节点后台任务分批回收。
- 首次同步的 `DeviceReady` 沿用本仓的 `mp_platform.async_job`。账号授权的首次基线和事件在同一数据库事务写入，事件按租户和授权元组去重。写入失败回滚这两项，返回已读到的同步位置。成功的 Wire2 响应完成出站入队后，原授权的事件获得领取资格。已完成的历史基线保留原状态。
- `mp-im::device_ready` 提供已释放载荷的校验、授权幂等键及按顺序执行的具名钩子。队列适配器传入已领取任务的租户。平台 worker 继续管理任务类型、租约、恢复与重试。
- 启用 IM 的平台 worker 复用 `async_job_runner` 租约，仅领取和回收 `im.device_ready`。钩子在 worker 启动前按稳定名称注册，按注册顺序接收同一授权事件。失败沿用队列重试，钩子以授权范围实现幂等。欢迎消息的 `random_id` 沿用补充设计 §6.6 的 SHA-256 字节规则。
- 首次同步前已写入的普通明文可通过原私聊历史 RPC 读取。PostgreSQL 在租户事务中按宿主及双方账号匹配消息，在应用分页前限定有效协议 ID 和已可见内容。
- 原 `messages.getDialogs` 从宿主租户事务读取当前账号的会话快照和顶部消息。旧版发送写会话快照时使用相同范围。回退根据当前宿主的双向私聊记录重建没有快照的列表。
- 现有 SDK 差量请求携带本地 `seq`。已由差量提交的账号 `UpdateNewMessage` 按 PTS 过滤，同包其他更新及独立的新 `seq` 继续处理。`seq=0` 的包跳过序列检查并保留已存序列。旧差量页仍采用页尾的账号位置。
- SDK 的账号位置 `pts`、`qts`、`date`、`seq` 统一用 `i64` 保存及恢复。SQLite 复用原整数列，redb 可读取旧 bincode 记录，启用 SQLite 的 WASM 快照记录编码版本并在写入时更新。旧版差量请求仅对协议中定义为 `int32` 的字段做饱和转换。
- 原生 SQLite 与 WASM 的普通账号差量复用差量应用器，在一次存储批次保存页面数据与账号游标。SQLite 批次内的局部写入以保存点执行，WASM 先应用私有快照。只有持久提交成功后，SDK 才推进内存游标并发出页面事件。
- 默认 redb 后端也支持差量批次。批内的读取和写入共用一个线程绑定的写事务，正常读取走数据库快照。批次最终提交后再发布游标与事件，失败时整页回滚。
- `UpdatesSyncManager` 将普通实时包的消息、会话、历史缺口和账号游标通过同一个存储批次写入。批次提交成功后才在运行态发布游标及按包顺序派发事件。涉及旧 QTS 的包通过逐条确认流程处理。
- 同一同步管理器的推送和差量共用本地提交锁，等待 `getDifference` 响应期间允许推送写入。若本地位置在请求后已前进，降位页与 `TooLong` 响应先从当前账号游标重查，再提交页面数据或决定是否重建历史。
- Rust SDK 的 `ProtocolClientRpcTransport` 读取已认证 Wire2 会话的选中能力。启用 v2 时，基线和差量页使用 `sync_state`，请求使用完整 `from_state`。按键合并的 SEQ 条目和设备 QTS 可以稀疏，仍须按顺序落在本页范围内。设备 QTS 的已应用与已确认位置独立持久化。重连从确认位置起步，同轮续页使用上一页覆盖位置。
- 普通明文页与开放设备条目同批提交。已完成首轮差量的连接直接处理连续 QTS，跳号时从应用位置取件，提交后按条数和时间确认。同一链路的首次权威 QTS 超前报告可原子更正位置，第二次报告停止该链路同步并发出致命 `sync_error`。E2EE 密钥和加密内容的应用随对应能力交付。
- 协商 v2 的会话若通过旧实时入口送入推送，SDK 返回错误并保留完整游标，避免超过 32 位的 PTS 被饱和值覆盖。实际 v2 接收路径按 9.5 跟踪。
- SDK v2 游标以宿主应用 ID、Wire2 SESSION 的账号引用和设备引用为键。首次建立该范围的本地游标时使用 `getState`，重开时恢复该范围已提交的位置。同设备的新授权返回 `428 SYNC_BASELINE_REQUIRED` 时，调用 `getState` 建立服务端基线，再从本地已提交位置重试一次。普通明文页及其范围游标在同一批次写入。
- Wire2 接收循环在已认证且协商 v2 的连接上消费 `STREAM_ADVANCED`、`PUSH_OVERFLOW`、`RESYNC_REQUIRED`，通知 SDK 同步管理器按当前账号游标补拉。还未消费的唤醒可以合并。已有差量在途时，唤醒等到该次同步释放差量槽后读取已提交的游标。`RUN_EVENT_AVAILABLE` 继续交给既有 Wire2 观察者。
- SDK 按 PUSH 到达时的宿主、账号和设备接收 `UpdateMessage`。连续的普通文本私聊以 `StoredMessage.key.conv_seq` 作为本地会话消息编号，并用包内 64 位 PTS 更新设备游标。消息、会话、历史缺口和 PTS 在同一批次写入，重复位置跳过。发现缺口、不支持的组合或批次失败时，从提交位置转入差量。其他队列字段需由各自的处理器应用。
- 明文发送以单个对话批次作为事务边界。幂等校验、序列分配、消息和同步写入同事务完成。客户端本地原子应用消息与游标，再确认已处理的设备收件箱位置。
- 按 zymi-windows 服务端详细设计（`8a8d18b`，§4.9–§4.11、§6.3、§10.2–§10.6）接入文本私聊发送。以当前认证宿主和已建立基线的会话为入口。在租户事务中依次锁定会话、更新双方会话列表行、按账号升序分配 PTS。迁移 0116 保存会话头、消息信封和原始发送回执。相同整批重试返回已存键、日期和 PTS，载荷变化或部分重叠返回 409。对端被拉黑、已删除或只属于其他宿主时，统一返回 `CONVERSATION_NOT_ALLOWED`。
- SDK 的文本 PUSH 与差量共用 `StoredMessage` 映射。差量按信封自带的 PTS 与旧投影顺序还原本页位置，在账号提交锁内应用尚未覆盖的消息，并一起保存设备游标。分片以完整位置续拉。当前本地时间线使用共享的会话消息编号。按 zymi-windows 客户端设计（`8a8d18b`，E5）继续验证宿主切换时的缓存重建与旧消息编号隔离。
- SDK 为现有的私聊会话提供设备范围内的置顶视图，对应 zymi-windows 客户端设计 M-6 的会话列表和事件。该视图根据已认证设备状态和当前协议用户 ID 生成。按投影后的顺序计算分页边界。推送与差量在提交原始条目和位置后才交付最终会话事件。
- 宿主按启动配置 `MP_WIRE2_ENVELOPE_V2_HOSTS` 投放。判断使用 Noise 中的 `app_ref`，认证和恢复再校验完全相同的租户及协议 `app_id`。列表为空时新连接使用旧版协议，客户端未提议能力时保持旧版协商。使用移除宿主后的节点配置重启完成关闭。
- 先以宿主为单位接入明文 DM；E2EE、群组与信封 P2P 数据面随对应功能上线。数据库迁移追加列和表，保留已有租户数据。启用与回退依赖新旧客户端的真实兼容验证。

## Risks / Trade-offs

- [上游测试依赖已删除的 channel / contacts 代码，如 `im_send_media_channel_postgres_test`] → 先跑全量找出依赖链；被依赖的仓储与 handler 保留编译但不注册 RPC；严禁改测试断言求绿（AI-TDD）。
- [删除独立登录入口后上游测试用这些入口造用户] → 测试夹具改用 `test_support` 写平台终端用户和 IM 映射，并在 `PlatformSessionAuthenticator` 前签发测试 token。
- [Harmony Push 无上游实现、需外部账号] → G3 前备齐开发者账号与真机（proposal 前置条件）；第 8 周先以录制样本做契约测试，真机验证放第 12–13 周。
- [确定性 `im_device_id` 碰撞] → `ab_im.device_ids` 主键冲突即拒绝并告警，不覆盖。
- [依赖 iroh 公共中继，网络受限地区不可达] → 直连失败自动转邮箱（at-least-once），G4 演示在同一局域网与蜂窝网各验证一次。
- [ADR 未及时通过导致凭据接口与 P2P 表无法合入] → ADR 在第 1–2 周提交，阻塞时先在 feature 分支开发，合入以 ADR 编号为前提。
- [f3 证书与吊销在第 8–10 周才稳定] → 第 9 周前用 f3 签发器的测试实现（同一校验规则）开发，G3 后切真实服务。

## Migration Plan

1. 迁移：`ab_im` 0100+ 迁移（f2 已登记）之后追加 `ab_im_p2p` 与 `mp_im`（`user_map`、`miniapp_bot`、`session`，DDL 见 `mp-im.md` §2b），均只在 `mp-migrate up --features im` 执行；`rg -l 'p2p_' migrations` 门禁改为“只允许出现在 `migrations-im/`”。
2. 部署：staging 增加 `MP_ROLE=im` Deployment（2 副本，`ops/deployment.md` §3），compose `--profile im`；8081 经 L4/WSS 暴露。
3. 开通：`mp-server seed sample-app --with-im` 为演示宿主写映射；推送凭据经 `tenant.host_apps.push_credentials.put` 配置。
4. 回滚：IM 全部在 feature `im` 与 `MP_ROLE=im` 之后；回滚即下线 `im` Deployment 并以不含 `im` 的镜像部署，迁移为 expand-only 不回滚。

## Open Questions

- iroh 中继是否自建（`01-review-and-readiness.md` §5，P7 / MVP5 决定）：不影响 F 的规格与任务，F 用公共中继。
- Harmony Push 的回执能力是否可用于送达统计：F 只以真机看到通知为准，统计口径 MVP5 定。
