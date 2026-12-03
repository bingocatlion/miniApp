# Spec Delta

## Purpose

定义基座版 F 中 IM 协议服务的运行态行为：feature 与角色门控、以平台身份（设备会话 → mp_user → IM 账号）换取协议连接凭据、wire2 连接鉴权、单聊收发、离线同步、多实例路由与租户隔离。

## ADDED Requirements

### Requirement: 消息信封 v2 可以与旧版协议共存

服务 SHALL 保留现有方法号与字段，并追加消息信封、同步队列和三条 v2 方法的 wire 定义。新同步游标 SHALL 使用 64 位整数。客户端兼容验证通过后，服务才可向开启该能力的宿主协商 v2。

#### Scenario: 新旧协议定义同时编译
- **WHEN** SDK 与服务端以同一份描述符编译
- **THEN** `messages.send`、`messages.getInbox` 和 `messages.ackInbox` 的方法号分别为 `820001`、`820002` 与 `820003`，旧客户端字段含义保持一致

#### Scenario: 设备在断线后恢复同步
- **WHEN** 经平台认证的设备以最近已持久化的位置恢复 v2 同步
- **THEN** 设备仅收到其宿主与设备范围内的后续更新，并可确认已持久化的收件箱位置

#### Scenario: 明文消息批次重发
- **WHEN** 已启用 v2 的两个宿主用户之间发送明文 DM 批次并以相同 `random_id` 重试
- **THEN** 服务返回已提交的位置，且重试不会重复生成消息或同步事件

### Requirement: IM 运行态受 feature 与角色双重门控
`mp-server` 默认构建 MUST NOT 链接 `mp-im-protocol`。在 `mp-server` 的兼容运行方式中，以 `--features im` 构建且 `MP_ROLE` 含 `im` 的实例 SHALL 在 `PROTOCOL_SERVER_PORT`（默认 8081）监听 wire2 协议服务。feature 关闭时所有 `/v1/open/im/*` 与 IM 相关路由 SHALL 统一返回 3800 `ImDisabled`。

#### Scenario: 默认构建不含 IM 协议依赖
- **WHEN** 执行 `cargo tree -p mp-server -i mp-im-protocol`（默认 feature）
- **THEN** 输出为空或报告未找到该包

#### Scenario: 非 im 角色不监听协议端口
- **WHEN** `--features im` 构建的实例以 `MP_ROLE=api,auth` 启动
- **THEN** 8081 端口无监听，`/api/v1/health/ready` 的 `checks` 不含 `im` 失败项

#### Scenario: im 角色就绪检查
- **WHEN** `--features im` 构建的实例以 `MP_ROLE=im` 启动，协议服务已监听 8081，配置的 Updates 存储与其他必需依赖均就绪
- **THEN** `/api/v1/health/ready` 返回 200，`checks.im` 为通过

#### Scenario: im 存储未就绪
- **WHEN** 启用 `im` 角色且配置的 Updates 存储初始化失败
- **THEN** `/api/v1/health/ready` 返回 503，`checks.im.status` 为 `down`

#### Scenario: feature 关闭时 IM 接口返回 3800
- **WHEN** 默认构建的实例收到 `POST /oauth2/im:credentials`
- **THEN** 返回 HTTP 404、`code=3800`、`error_key=error.im.disabled`

#### Scenario: 兼容网关的关闭等待中断后继续清理
- **WHEN** 调用方取消关闭等待，此时网关仍有周期任务或宿主清理未完成
- **THEN** 运行周期维持已占用，拒绝启动重复周期
- **AND** 下次关闭等待继续清理，周期任务结算且宿主清理完成后才允许再次启动

### Requirement: IM 网关可独立构建和部署

IM 网关 SHALL 提供独立的可执行产物和镜像，生产依赖不包含 `mp-server`。独立进程使用已配置的身份适配器、应用映射及存储，对客户端保留 Wire2 认证、收发、恢复与就绪行为。

#### Scenario: 平台 Auth 与 IM 网关分开运行
- **WHEN** Auth 签发有效的 IM 设备凭据，两个独立网关实例共用已迁移的 PostgreSQL 及 Redis
- **THEN** 两节点通过就绪检查，客户端可以分别在不同节点认证并收发私聊，网关切换后可恢复连接并补齐离线消息

#### Scenario: 网关启动拒绝非法的 Wire2 宿主清单
- **WHEN** 兼容或独立网关配置了格式错误、非法或重复绑定的 `MP_WIRE2_ENVELOPE_V2_HOSTS`
- **THEN** 网关在监听前返回配置错误，错误正文只包含设置项名称和校验原因

#### Scenario: PostgreSQL IM 宿主选择分发能力
- **WHEN** `mp-server` 禁用默认 feature，并启用 `diesel-backend,im`
- **THEN** 生产依赖不含 `mp-miniapp` 和 `mp-dist`，IM 凭据和设备注册仍注册，清单、清单令牌轮换、启动检查和 SDK 事件上报按未挂载路由响应
- **AND** 默认平台构建继续注册清单、清单令牌轮换、启动检查和 SDK 事件上报
- **AND** 两种构建的设备注册沿用同一个响应格式和首次令牌签发行为

#### Scenario: 将 PostgreSQL IM 宿主源码迁入独立工作区
- **WHEN** 从提交生成源码工作区，目标目录与平台工作区分开
- **THEN** `mp-server`、`mp-im-gateway` 和 `mp-migrate` 可使用导出锁文件构建，业务分发库和 SDK 目录不在源码包中
- **AND** 契约目录、IM 协议、角色、RLS 与 `core,im` 迁移可从该源码包读取

### Requirement: 可迁移宿主独立装配小程序 SDK 授权

默认平台构建 SHALL 装配小程序 SDK 授权码及令牌入口，应用、宿主绑定和用户同意由小程序域校验。迁移构建使用 `diesel-backend,im`，SHALL 提供平台设备会话及 IM 凭据交换，通过平台身份验证已有用户令牌。

#### Scenario: 迁移构建与平台构建公开各自的 OAuth 路由

- **WHEN** 分别构建迁移宿主与平台宿主
- **THEN** 两种构建均可提供 IM 凭据交换，SDK 授权码和设备令牌兑换入口仅由启用小程序 SDK 授权的构建注册

### Requirement: IM 与小程序的 Wire2 业务协议各自演进

IM 方法、类型及描述符 SHALL 保留在 `im.protocol`。小程序新增 Wire2 业务协议时 SHALL 使用单独的 `api.proto`、`types.proto`、版本化 protobuf package、生成模块和描述符。共享网关分发的方法号 MUST 在 Wire2 方法清单中唯一。

#### Scenario: 首个小程序业务协议加入
- **WHEN** 构建新增小程序协议的版本
- **THEN** 两组描述符可独立加载，小程序类型不进入 `im.protocol`，既有 IM 方法号、protobuf 字段号和全限定名保持兼容

### Requirement: IM 连接凭据只能由平台身份换取
`oauth.im.credentials`（`POST /oauth2/im:credentials`）SHALL 接受已绑定用户的设备会话 `Authorization: Device mpdv_…`，或 scope 含 `im.session` 的用户 token `mpat_`，并签发协议连接凭据 `{protocol_token, expires_in, im_app_id, im_user_id, im_device_id, endpoint, wire_major, server_static_key, device_certificate}`。`expires_in` 默认 900 秒（`IM_CREDENTIAL_TTL_SECS`）。设备证书依 ADR-0003 签发。

租户关闭 P2P 时，签发普通 IM 连接凭据并省略 `device_certificate`。

#### Scenario: 设备会话换取凭据
- **WHEN** 宿主用户 A 的设备会话 `mpdv_`（已经 `dist.host_sessions.issue` 绑定 `mp_user`）携带有效的 Noise 公钥签名调用 `oauth.im.credentials`
- **THEN** 返回 200，`data` 含 `protocol_token`、`expires_in=900`、正数 `im_app_id`、`im_user_id`、`im_device_id`，`endpoint` 以 `wss://` 开头

#### Scenario: 同一用户重复换取凭据时 IM 身份稳定
- **WHEN** 同一 `mp_user` 在同一设备上两次调用 `oauth.im.credentials`
- **THEN** 两次返回的 `im_user_id` 与 `im_device_id` 相同，`protocol_token` 不同

#### Scenario: 用户 token 缺少 im.session
- **WHEN** 调用方使用 scope 不含 `im.session` 的 `mpat_`，并附有效设备会话和签名证明调用 `oauth.im.credentials`
- **THEN** 返回 HTTP 403、`code=3801`

#### Scenario: 用户 token 换取与设备绑定的 IM 凭据
- **WHEN** `Bearer mpat_` 持有 `im.session`，`X-Device-Session` 属于同一租户和账号，小程序在该设备宿主的运行授权有效，且设备公钥签名证明有效
- **THEN** 签发绑定该设备和宿主的 IM 凭据，原访问令牌与设备会话都能使 IM 授权失效

#### Scenario: 拒绝其他账号或宿主的设备会话
- **WHEN** `Bearer mpat_` 和 `X-Device-Session` 指向不同租户或账号，或小程序在该设备宿主没有运行授权
- **THEN** 拒绝签发，且不分配 IM 标识

### Requirement: 设备会话签名绑定 Noise 公钥
两种签发路径 SHALL 要求 `X-Wire2-Device-Key` 携带 32 字节 X25519 公钥和 `X-Wire2-Device-Proof` 携带 64 字节 Ed25519 签名，两者均为十六进制。签名密钥 MUST 为当前设备会话已登记的设备密钥。签名输入按顺序连接 `mp-im:wire2-device-key:v1` ASCII 字节、一个零字节、完整 `mpdv_` 的 SHA-256 摘要和原始 X25519 公钥。

#### Scenario: Noise 公钥证明不通过
- **WHEN** 已绑定用户的设备会话使用缺失或无效的 Noise 公钥证明换取 IM 凭据
- **THEN** 返回 3411 `device_proof_invalid`，不分配 IM 标识

### Requirement: 凭据签发在身份失效时失败关闭
`oauth.im.credentials` MUST 在以下情况拒绝签发且不分配任何 IM 标识：设备会话未绑定用户（3801，`details.reason=account_not_bound`）、设备会话或设备密钥已吊销（3414）、宿主 App 未启用 IM（3800，`details.reason=host_not_enabled`）、租户在 `auth_policy.disabled_scopes` 禁用 `im.session`（3801，`details.reason=tenant_disabled`）、租户封禁（1301）。

#### Scenario: 未绑定用户的设备会话
- **WHEN** 只完成设备挑战、未绑定宿主用户的 `mpdv_` 调用 `oauth.im.credentials`
- **THEN** 返回 `code=3801`、`details.reason=account_not_bound`，`mp_im.user_map` 无新行

#### Scenario: 已吊销设备
- **WHEN** 设备密钥 `state=revoked` 后用其设备会话调用 `oauth.im.credentials`
- **THEN** 返回 HTTP 401、`code=3414`

#### Scenario: 宿主 App 未启用 IM
- **WHEN** 设备所属宿主 App 在 `ab_im.tenant_app_id_mappings` 中无当前环境的映射
- **THEN** 返回 `code=3800`、`details.reason=host_not_enabled`

#### Scenario: 租户关闭 IM scope
- **WHEN** 租户禁用 `im.session`，其用户携带有效设备会话换取凭据
- **THEN** 返回 HTTP 403、`code=3801`、`details.reason=tenant_disabled`，IM 标识无新增

#### Scenario: 所属租户暂停
- **WHEN** 用户凭所属租户尚未到期的设备令牌换取凭据，而租户当前处于暂停状态
- **THEN** 返回 HTTP 403、`code=1301`，IM 标识无新增

### Requirement: IM 账号由 mp_user 派生且不可另行注册
每个 `mp_user` 在 IM 中 SHALL 至多对应一个协议用户。首次签发凭据时分配 `im_user_id`，写入 `mp_im.user_map(mp_user_id, im_user_id, tenant_id)`。IM 展示资料 SHALL 按请求从该映射关联的 `mp_auth.mp_user` 读取，并受当前租户和宿主限制。协议 `device_id` SHALL 由 `device_key` 确定性派生。并发首次请求 MUST 只产生一个映射。

#### Scenario: 并发首次换取只分配一个 IM 用户
- **WHEN** 同一 `mp_user` 的两台设备并发首次调用 `oauth.im.credentials`
- **THEN** `mp_im.user_map` 中该 `mp_user_id` 只有一行，两次响应的 `im_user_id` 相同、`im_device_id` 不同

#### Scenario: IM 资料反映平台用户的当前状态
- **WHEN** 已映射的平台用户更新资料后，同租户和同宿主内的认证连接查询该协议用户
- **THEN** 返回平台用户的最新可展示资料，其他宿主或租户的连接无法用该协议用户 ID 读取资料

### Requirement: 上游独立注册与登录入口关闭
协议服务 MUST NOT 提供任何创建账号或以口令、验证码、Web token、passkey 登录的方法；`auth.register`、`auth.login`、`auth.signUp`、`auth.signIn`、`auth.sendCode`、`auth.importWebTokenAuthorization`、`auth.initPasskeyLogin` 等上游入口 SHALL 返回协议错误 `METHOD_NOT_SUPPORTED`，且不产生数据库写入。

#### Scenario: 调用上游注册方法
- **WHEN** 已完成握手但未认证的连接发送 `auth.signUp` 请求
- **THEN** 返回 `METHOD_NOT_SUPPORTED`（12），平台终端用户与 IM 用户映射行数不变

#### Scenario: 方法清单不含独立登录入口
- **WHEN** 运行 `rpc_stub_inventory_contract_test`
- **THEN** 已注册方法集合中不含上述任一上游注册 / 登录方法名

### Requirement: wire2 连接使用 Noise_XK 握手并以协议 token 认证
客户端 SHALL 以 `Noise_XK_25519_ChaChaPoly_SHA256` 与凭据中的 `server_static_key` 完成握手，并在 `ClientAuth` 中出示 `protocol_token`；服务端 MUST 校验签名、过期时间与底层设备会话未吊销。认证存储不可用时 MUST 失败关闭并返回可重试的 `UNAVAILABLE`。

设备 JWT 的 Noise 公钥摘要和租户应用范围 MUST 与通道绑定。重认证 SHALL 保持已认证的底层设备会话。恢复 SHALL 重新校验当前授权和原 Noise 公钥。

#### Scenario: 有效 token 认证成功
- **WHEN** 客户端用 `oauth.im.credentials` 返回的凭据握手并认证
- **THEN** 会话状态为 `AUTHENTICATED`，身份的 `user_id`、`device_id`、`app_id` 与凭据中的 `im_user_id`、`im_device_id`、`im_app_id` 一致

#### Scenario: 过期 token 被拒
- **WHEN** 客户端出示 `expires_in` 已过的 `protocol_token`
- **THEN** 服务端返回凭据拒绝并关闭连接，不进入 `AUTHENTICATED`

#### Scenario: 认证存储故障
- **WHEN** 认证会话存储不可达时有客户端认证
- **THEN** 返回 `UNAVAILABLE`（8），`retryable=true`、`retry_after_ms=1000`

#### Scenario: 启用平台认证后拒绝旧身份
- **WHEN** 网关配置平台 IM 密钥后，客户端出示有效的旧网关 JWT 或切换前持久化的恢复令牌
- **THEN** 拒绝旧 JWT 和旧会话恢复，两者均无法进入已认证状态

### Requirement: 同一协议 app 内的单聊消息收发与幂等
已认证用户 SHALL 能向同一 `im_app_id` 内的其他用户发送单聊文本消息；服务端 MUST 以 `(sender, client_message_id)` 去重，重复发送返回首次的 `message_id`。消息对象 `encryption_mode` 非 0 MUST 被拒（E2EE 仅预留）。

#### Scenario: 在线双方收发
- **WHEN** 同一宿主 App 的用户 A 与 B 均在线，A 向 B 发送文本 "hello"
- **THEN** A 收到含 `message_id` 的成功响应，B 的连接收到该消息，内容为 "hello"

#### Scenario: 客户端重试不重复投递
- **WHEN** A 用相同 `client_message_id` 重发同一消息
- **THEN** 返回与首次相同的 `message_id`，B 只收到一条

#### Scenario: 跨协议 app 发送被拒
- **WHEN** A 向另一个宿主 App（不同 `im_app_id`）的用户发送消息
- **THEN** 返回 `PERMISSION_DENIED`（2），对方不收到消息

#### Scenario: 请求 E2EE 被拒
- **WHEN** 发送消息时 `encryption_mode=1`
- **THEN** 返回 `VALIDATION_FAILED`（4），消息不入库

#### Scenario: 规范 Wire2 私聊的宿主范围
- **WHEN** 已协商 v2 的连接调用 `messages.send` 并指定另一宿主，或在当前宿主发送给仅属于另一宿主的账号
- **THEN** 前者返回 `403 APP_ID_MISMATCH`，后者按 D13 返回 `400 CONVERSATION_NOT_ALLOWED`，两者均不写入消息

#### Scenario: 规范 Wire2 私聊拒绝密封批次
- **WHEN** 已协商 v2 的连接向明文私聊发送含 `sealed` 信封的 `messages.send` 批次，或请求附带 `e2ee` 上下文
- **THEN** 整批返回 `400 E2EE_CONVERSATION_NOT_ENCRYPTED`，消息、回执和 PTS 均保持原值

### Requirement: 离线消息与增量同步无缺口
用户离线期间收到的消息 MUST 持久化在 `ab_im` 协议存储；重连后客户端按本地 `pts` 拉取差量 SHALL 得到全部遗漏消息且顺序与服务端 `pts` 一致、无缺口无重复。

#### Scenario: 离线后重连补齐
- **WHEN** B 离线期间 A 发送 5 条消息，B 重连后以断线前的 `pts` 拉取差量
- **THEN** B 按发送顺序收到 5 条消息，本地 `pts` 前进 5

#### Scenario: 实时推送丢失后补差
- **WHEN** B 在线但某条实时推送因节点总线故障丢失，后续推送的 `pts` 出现跳号
- **THEN** 客户端检测到缺口并拉取差量，补齐缺失消息

#### Scenario: 兼容内存路径按宿主读取账号补差
- **WHEN** 同一协议账号参加两个应用，两侧分别分配 PTS、账号 SEQ 并写入更新
- **THEN** `updates.getState` 与 `updates.getDifference` 只使用认证连接所在应用的账号位置和更新队列

#### Scenario: 兼容按 ID 读取超出最近窗口的消息
- **WHEN** `messages.getMessages` 请求当前应用中可见、已建立协议 ID 索引的消息，且该消息超出最近记录窗口
- **THEN** 网关按认证应用查询该 ID，按请求顺序返回已授权消息并去重，继续按应用与成员关系过滤其他结果

#### Scenario: 兼容批量撤回按账号补差
- **WHEN** 同一获授权的调用者撤回两个不同私聊中的消息，且请求含重复或已不存在的 ID
- **THEN** 每个账号的日志只包含本次实际删除且该账号可见的消息 ID，重复提交不推进位置
- **AND** 各自的 PTS 步长等于该账号收到的消息 ID 数量

#### Scenario: 兼容私聊查询指定父消息的双向回复
- **WHEN** `messages.getReplies` 使用认证应用的私聊对端和指定父消息请求一页回复
- **THEN** 响应只包含当前会话双方发出的可见回复，按协议消息 ID 降序并应用排他边界
- **AND** 回复具有原生协议 ID 时，PostgreSQL 在应用偏移及页大小之前筛选父消息，超出近期窗口的匹配回复仍可读取

#### Scenario: 兼容私聊讨论仅返回所选会话的父消息和回复
- **WHEN** `messages.getDiscussionMessage` 使用认证应用内的私聊对端和父消息读取讨论
- **THEN** 网关在双方收发的可见消息中选择父消息和直接回复，并按协议消息 ID 降序返回最多 100 条
- **AND** 出站位置和未读数量根据同一页的消息计算，其他应用及其他私聊的数据不影响回执

#### Scenario: 兼容私聊的未读提及与近期位置只读取当前会话
- **WHEN** 已认证账号对应用内的私聊对端调用 `messages.getUnreadMentions` 或 `messages.getRecentLocations`
- **THEN** 近期读取只包含该应用中双方收发的消息
- **AND** 未读提及跳过出站及已标记为已读的消息，再应用请求的消息 ID 边界和偏移
- **AND** 近期位置可返回双方发出的位置消息，结果按协议 ID 降序且不超过请求页大小

#### Scenario: 兼容私聊浏览计数按所选对端的近期记录计算
- **WHEN** 已认证账号对应用内的私聊对端请求 `messages.getMessagesViews` 的读取模式
- **THEN** 网关从授权会话双方收发的近期记录读取浏览、转发与直接回复计数
- **AND** 输出保留请求顺序和重复项，近期会话中未找到的 ID 对应零计数

#### Scenario: 兼容群资料查询按认证应用读取成员分页
- **WHEN** 已认证账号调用 `messages.getFullChat` 查询当前应用内的群
- **THEN** 网关按该应用检查群成员资格、取群资料并分页列出同一应用的成员
- **AND** 另一应用的同群号记录不能授权访问或进入群资料回执

#### Scenario: 兼容群消息发送和撤回按生效应用选择接收者
- **WHEN** 账号发送群文本、媒体或相册消息，或撤回群消息
- **THEN** 网关以写入消息和 Updates 的同一应用检查成员资格及分页读取接收者
- **AND** 仅在其他应用具有同群号成员资格的账号不能发送或撤回当前应用消息，其他应用的成员也不会收到本次更新

#### Scenario: 转发在写入前校验来源群与目标群
- **WHEN** 兼容 `messages.forwardMessages` 的来源或目标为群
- **THEN** 网关以写入消息的同一应用检查调用方在每个群端点的成员资格
- **AND** 任一群不授权时返回 403，且消息、账号同步位置和 outbox 均不推进

#### Scenario: 同账号在两个应用维护各自的手动未读标记
- **WHEN** 同一个协议账号在两个应用调用兼容会话未读标记接口
- **THEN** 对端和父对端的授权、标记存储及账号 Updates 使用连接的生效应用
- **AND** 一个应用读取或清除标记不影响另一个应用，两个设备修改同一应用的不同会话时保留各自的结果
- **AND** 原默认应用的历史标记继续可读并可单独清除

#### Scenario: 兼容置顶会话使用已授权的会话资料及顶部消息
- **WHEN** 已认证账号查询当前应用的兼容置顶会话
- **THEN** 网关只返回该账号可访问的群、频道和私聊快照，维持置顶顺序
- **AND** 顶部消息与计数只使用当前应用的同一会话，已记录位置在最近窗口缺失时按精确 ID 补查
- **AND** 同应用其他私聊或其他应用的消息不能替代该顶部消息

#### Scenario: 兼容置顶修改先授权全部对端
- **WHEN** 账号在当前应用切换群或频道置顶，或者提交包含这些对端的重排
- **THEN** 网关在顺序写入或推进账号位置前校验每个显式对端属于该应用并且账号有访问资格
- **AND** 任何一个显式对端未授权时不写入这次请求的顺序和 Updates
- **AND** 非强制合并只追加当前仍有权访问的原置顶群与频道

#### Scenario: 兼容文件夹修改在校验整批对端后提交
- **WHEN** 已认证账号请求修改多个会话的文件夹
- **THEN** 网关在任何写入前验证全部选择器及其当前应用内的访问资格
- **AND** 格式或授权失败时所有会话和账号同步位置均保持原值
- **AND** PostgreSQL 批次写入失败时回滚整批，成功提交后才发布文件夹和会话状态更新

#### Scenario: 兼容会话列表以当前应用的可见集合计数和分页
- **WHEN** 已认证账号查询兼容 `messages.getDialogs` 的首页或续页
- **THEN** 快照须在当前应用可见才参与计数、排序和分页
- **AND** 只有同一应用内的群成员才能读取该群的会话、资料及消息
- **AND** 偏移指向已从可见集合移除的会话时，仅经应用内授权的快照可用于存储边界

#### Scenario: 指定私聊按应用和双方选取兼容顶部消息
- **WHEN** 已认证账号调用 `messages.getPeerDialogs` 读取指定私聊
- **THEN** 旧连接和协商 Wire2 的兼容结果都只从当前应用的两个消息方向选取最近记录
- **AND** 同一收件人的其他会话或其他应用的消息不参与选择，重复对端只出现一次
- **AND** 缺少可见历史时仍返回请求的兼容会话，顶部位置为 0

#### Scenario: 收藏会话使用当前应用的带类型选择器
- **WHEN** 账号浏览或按 ID 读取收藏会话
- **THEN** 校验父对端、游标及所有显式 ID 的应用与当前连接相同
- **AND** 父群或父频道只匹配同类型同编号的可见会话，按 ID 查询保留首个请求位置
- **AND** 可见游标从同一个活动排序后的集合选择续页，且较早的同号其他类型会话仍能返回

#### Scenario: 兼容内存路径按宿主读取频道补差
- **WHEN** 两个应用使用相同频道 ID，分别直接写入频道更新或消费总线事件
- **THEN** `updates.getChannelDifference` 只使用认证连接所在应用的频道 PTS 和更新队列

#### Scenario: 频道成员在受限 PostgreSQL 角色下读取补差
- **WHEN** 当前应用的频道创建者或有效成员从已知 PTS 请求 `updates.getChannelDifference`
- **THEN** 网关先校验频道可见性和成员身份，再按应用租户从该频道的日志读取差量
- **AND** 非成员、被封禁成员和应用不匹配的请求在读取频道 PTS 前被拒绝

#### Scenario: 兼容内存路径消费远端设备更新
- **WHEN** 节点消费指定应用、账号和设备的 QTS 事件，且本机没有为该事件分配位置
- **THEN** `updates.getState` 报告该设备当前 QTS，`updates.getDifference` 可返回对应更新，其他设备和应用的位置保持独立

#### Scenario: 原生 PostgreSQL 设备 SEQ 批次重投
- **WHEN** 同一设备的批次在写入第二条队列记录时失败
- **THEN** 事件去重、连续设备序号和本批次队列行随事务回滚
- **AND** 重投原事件可从相同位置开始，提交后仅通知一次，设备可续拉并只确认该次覆盖的区间

#### Scenario: 设备已有活跃队列时恢复原生 PostgreSQL 死信
- **WHEN** 自动重放收到有源事件 ID 的原生设备批次事务失败记录，同时设备仍保有其他批次及确认水位
- **THEN** 重放器按源事件 ID 恢复失败批次，其他批次及其确认水位保持原状态
- **AND** 同一失败事件重复出现时复用已提交批次，原生后端暂不可用的记录进入退避重试

#### Scenario: 原生 PostgreSQL 已提交的设备通知在总线恢复后补发
- **WHEN** 带源事件 ID 的设备 SEQ 批次已提交，但总线发布失败或工作器重启
- **THEN** 工作器从与批次一起提交的待发布记录恢复同一设备、同一区间，按总线确认清除待发布标记
- **AND** 补发不分配新位置，只使用该批次尚未确认且仍有效的队列行，其他批次保留自己的区间

### Requirement: 多实例集群注册与跨实例路由
每个 `im` 角色实例 SHALL 通过 Redis 注册到 `ClusterRuntime` 并每 30 秒心跳；90 秒无心跳判定为可疑，150 秒判定为死亡并触发故障转移。发往连接在另一实例上的用户的消息 MUST 经节点总线路由到该实例投递。

#### Scenario: 跨实例投递
- **WHEN** 两个 `im` 实例运行，A 连接实例 1、B 连接实例 2，A 向 B 发消息
- **THEN** B 在实例 2 的连接上收到该消息

#### Scenario: 跨实例输入状态以接收节点的会话为准
- **WHEN** 接收账号在两个应用有连接，且同应用多台设备中有一台是输入请求的发起设备
- **THEN** 投递节点 SHALL 仅向接收账号在目标应用的正常连接发输入状态，并排除发起设备。输入状态不进入消息差量及外部推送

#### Scenario: 实例失联后被摘除
- **WHEN** 实例 2 停止心跳超过 150 秒
- **THEN** 注册表将其标记为 dead 并触发故障转移，B 重连到实例 1 后可拉取期间消息

#### Scenario: Redis 不可用时降级
- **WHEN** Redis 不可达
- **THEN** `/api/v1/health/ready` 中 `redis` 为 `degraded` 但不阻塞就绪，跨实例消息由客户端 `pts` 补差送达

#### Scenario: Redis 恢复时重新登记
- **WHEN** 网关在 Redis 不可达时启动，或运行中的 Redis 连接中断后恢复
- **THEN** 网关在后续心跳自动重新登记，现有共享分片归属保留，网关继续使用 Redis 共享成员视图

### Requirement: 身份撤销联动断开 IM 连接
设备密钥吊销、宿主会话吊销（`dist.host_sessions.revoke`）或用户停用时，系统 SHALL 在 60 秒内关闭该设备或用户的全部 IM 连接（状态 `REVOKED`），且其后的凭据请求返回 3414。

#### Scenario: 宿主会话吊销后断开
- **WHEN** 宿主服务端对用户 A 调用 `dist.host_sessions.revoke`
- **THEN** A 的 IM 连接在 60 秒内收到 `REVOKED` 并被关闭，A 再次调用 `oauth.im.credentials` 返回 3414

#### Scenario: 用户撤销当前应用授权后断开
- **WHEN** 两个用户使用同一应用各自的用户 Bearer 建立 IM 连接，用户 A 撤销该应用授权
- **THEN** A 的连接在 60 秒内收到加密的 `SESSION(REVOKED)` 并以 WebSocket 1008 关闭，原 IM 凭据和恢复票据均无法重新入网，用户 B 仍可执行 IM RPC

### Requirement: 协议存储按租户隔离
`ab_im` 表的读写 MUST 在租户事务内执行：协议 `app_id` 经 `tenant_app_id_mappings` 解析租户，未映射的 `app_id` 写入被拒；未设置租户时 RLS 返回 0 行；租户 A 的事务看不到租户 B 的协议数据。

#### Scenario: 未映射 app_id 写入失败关闭
- **WHEN** 以未在 `tenant_app_id_mappings` 中登记的 `app_id` 写入 `ab_im` 消息表
- **THEN** 写入被拒绝并回滚

#### Scenario: 未设租户读取为空
- **WHEN** 未执行 `SET LOCAL ab.tenant_id` 直接查询 `ab_im` 消息表
- **THEN** 返回 0 行

#### Scenario: 跨租户不可见
- **WHEN** 在租户 B 的事务内查询租户 A 的会话
- **THEN** 返回 0 行
