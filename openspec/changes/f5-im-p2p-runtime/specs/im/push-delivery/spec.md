# Spec Delta

## Purpose

定义 IM 离线推送的行为契约：宿主 App 维度的 APNs / FCM / Harmony Push 凭据配置与保密、设备推送 token 登记、离线触发与通道选择、失败重试与失效 token 清理，以及三通道端到端送达。

## ADDED Requirements

### Requirement: 推送凭据按宿主 App 与通道配置
`tenant.host_apps.push_credentials.put`（`PUT /api/v1/tenant/host-apps/{host}/push/{provider}`）SHALL 仅允许 TenantHostAdmin+（限名下宿主）为 `provider ∈ {apns, fcm, harmony}` 写入凭据，凭据以 KMS 信封加密存入 `mp_identity.push_credential.credential_enc`，每次写入 `revision` 加 1 并写审计。`delete` 删除对应行。

#### Scenario: 宿主管理员写入 APNs 凭据
- **WHEN** 名下宿主的 TenantHostAdmin 以合法 APNs 凭据调用 `push_credentials.put`，`provider=apns`
- **THEN** 返回成功，`push_credential` 中 `(host_app_id, 'apns')` 行存在，`credential_enc` 不含明文 key，产生一条审计记录

#### Scenario: 非名下宿主被拒
- **WHEN** TenantHostAdmin 为不在其名下的宿主 App 写入凭据
- **THEN** 返回 HTTP 403、`code=1103`，表无变化

#### Scenario: 非法 provider
- **WHEN** 路径 `provider=wns`
- **THEN** 返回 HTTP 400、`code=1001`，`details.fields` 含 `provider`

### Requirement: 推送凭据写入时校验格式且永不回显
写入凭据 MUST 按通道校验必填字段：APNs 需 `team_id`、`key_id`、`bundle_id`、PKCS#8 私钥；FCM 需含 `project_id`、`client_email`、`private_key` 的服务账号 JSON；Harmony 需 `project_id`、`client_id`、`client_secret`。任何接口响应、日志与审计 MUST NOT 包含凭据明文。

#### Scenario: 缺少字段被拒
- **WHEN** 写入 FCM 凭据缺少 `private_key`
- **THEN** 返回 `code=1001`，`details.fields` 含 `private_key`，不写入

#### Scenario: 响应与日志不回显
- **WHEN** 写入成功后读取响应体、INFO 日志与审计详情
- **THEN** 三者均不包含私钥或 `client_secret` 原文（泄漏扫描哨兵 `MP_SENTINEL_` 零命中）

### Requirement: 设备推送 token 登记绑定 IM 设备
已认证的 IM 连接 SHALL 通过 `account.registerDevice` 登记 `{provider, token}`，登记记录绑定当前 `im_user_id`、`im_device_id` 与租户；同一设备再次登记 MUST 覆盖旧 token；`account.unregisterDevice` 删除该设备 token。

#### Scenario: 覆盖旧 token
- **WHEN** 同一 IM 设备先后登记 token T1 与 T2
- **THEN** 该设备只保留 T2，向其推送只发往 T2

#### Scenario: 未认证连接不能登记
- **WHEN** 未认证连接调用 `account.registerDevice`
- **THEN** 返回 `AUTH_REQUIRED`（1），不写入

### Requirement: 平台设备推送 RPC 公开验收
平台公开注册 `account.registerDevice` 与 `account.unregisterDevice` 前 MUST 验证 PostgreSQL 和 ScyllaDB 的登记、换绑和解绑，并使用原生 SDK 和 WASM 运行时验证推送令牌生命周期。两个方法共用一套版本化验收记录。

#### Scenario: 验收仍有待验证项
- **WHEN** 任一数据库或 SDK 运行时缺少通过的验收记录
- **THEN** 两个 RPC 保持显式 unsupported，且不会在生产网关接入验收装配

### Requirement: 仅对无在线连接的设备触发离线推送
消息写入后，接收用户的每个已登记 token 的设备若在全部 `im` 实例上均无在线连接，系统 SHALL 为其生成一次推送任务；有在线连接的设备 MUST NOT 收到推送。推送载荷 MUST 只含通知类型、会话引用与未读数，不含消息正文。

#### Scenario: 离线设备收到推送
- **WHEN** B 有两台设备，设备 1 在线、设备 2 离线，A 向 B 发消息
- **THEN** 只为设备 2 生成推送任务，设备 1 通过连接收到消息

#### Scenario: 载荷不含正文
- **WHEN** 检查发往推送通道桩的请求体
- **THEN** 载荷不含消息文本，含会话引用与未读数

#### Scenario: 普通私聊通知引用只可由会话成员解析
- **WHEN** 支持消息信封的设备重连并建立同步基线后，仅使用推送的 `conv_…` 调用 `messages.getPeerDialogs`
- **THEN** 当前租户和宿主内属于该私聊的账号收到唯一的 `DialogItem`，同一引用对其他账号、宿主或租户返回空列表

### Requirement: 推送通道按设备 token 的 provider 选择凭据
推送任务 SHALL 使用设备所属宿主 App 在 `push_credential` 中对应 `provider` 的凭据发往 APNs、FCM 或 Harmony Push。宿主 App 缺少该通道凭据时 MUST 跳过推送并计数，消息仍可在用户下次连接时拉取。

#### Scenario: 宿主缺少 Harmony 凭据
- **WHEN** 离线设备 token 的 `provider=harmony`，而其宿主 App 无 `harmony` 凭据
- **THEN** 不调用任何推送通道，消息保留在离线队列，用户重连后可拉取

### Requirement: 推送失败按类别重试或清理
暂时性失败（HTTP 5xx、429、超时）SHALL 进入重试队列，最多 3 次，退避基数 60 秒指数递增；token 失效（APNs 410 / `BadDeviceToken`、FCM `UNREGISTERED`、Harmony 等价错误）MUST 删除该 token 且不再重试；凭据被拒（如 APNs 403）SHALL 计数 `mp_im_push_credential_invalid_total{provider}` 并站内信通知该宿主的 TenantHostAdmin。

#### Scenario: 暂时性失败重试
- **WHEN** 推送通道返回 503
- **THEN** 任务进入重试队列，第 1 次重试不早于 60 秒后，3 次均失败后标记失败不再重试

#### Scenario: token 失效被清理
- **WHEN** APNs 返回 410 `Unregistered`
- **THEN** 该设备 token 被删除，后续消息不再向其推送

#### Scenario: 凭据被拒
- **WHEN** APNs 返回 403
- **THEN** `mp_im_push_credential_invalid_total{provider="apns"}` 加 1，名下 TenantHostAdmin 收到站内信，`push_credential` 行不被修改

### Requirement: 设备推送 token 按租户隔离
设备推送 token 的读写 MUST 在租户事务内进行；任何推送任务 MUST NOT 使用其他租户宿主 App 的凭据或向其他租户的设备推送。

#### Scenario: 跨租户读取为空
- **WHEN** 在租户 B 的事务内查询租户 A 用户的设备 token
- **THEN** 返回 0 行

### Requirement: 三通道离线推送端到端送达
在已配置真实凭据的测试宿主上，iOS、Android（FCM）与 Harmony 测试设备 SHALL 在离线（App 退到后台且 IM 连接断开）时收到由他人 IM 消息触发的系统通知，消息写入到通知到达的 p95 不超过 10 秒。

#### Scenario: 三通道真机送达
- **WHEN** 用户 A 向分别登录在 iOS、Android、Harmony 真机且已离线的用户 B 发送消息
- **THEN** 三台设备均显示系统通知，点击后重连 IM 并拉取到该消息
