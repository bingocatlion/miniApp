# Spec Delta

## Purpose

定义宿主用户映射为平台终端用户 `mp_user(source=host)` 的规则、宿主会话的签发与吊销，以及基于每租户 `tenant_key` 的 `device_hash`、`openid`、`unionid` 稳定派生与域分隔规则。

## ADDED Requirements

### Requirement: 宿主会话仅限宿主映射宿主
`dist.host_sessions.issue` SHALL 只对 `host_app.user_source = host` 的宿主可用；`user_source = native` 的宿主调用 MUST 返回 `PermissionDenied`（1103，`details.reason = "user_source_native"`），同一宿主不混用两种用户来源。

#### Scenario: 原生账号宿主调用
- **WHEN** `user_source=native` 的宿主以有效签名调用 `POST /v1/dist/host-sessions:issue`
- **THEN** 响应 `code=1103` 且 `details.reason="user_source_native"`

### Requirement: 宿主用户 upsert
`dist.host_sessions.issue{host_user_id, profile?, ttl?}` SHALL 校验 `host_user_id` 为 1–128 字符，按 `(tenant_id, host_app_id, host_user_id)` upsert `mp_user(source=host)` 并更新 `nickname`、`avatar_url`；已存在用户 `state ∈ {banned, deleted}` 时返回 `UserDisabled`（1200）且不签发令牌。

#### Scenario: 同一宿主用户两次签发
- **WHEN** 同一 `host_user_id` 先后两次签发宿主会话，第二次 `profile.nickname` 不同
- **THEN** 两次映射到同一 `user_ref`，`mp_user.nickname` 为第二次的值

#### Scenario: 不同宿主同一 host_user_id
- **WHEN** 宿主 H1 与 H2 各自用 `host_user_id="u1"` 签发
- **THEN** 得到两个不同的 `user_ref`

#### Scenario: 被封禁用户
- **WHEN** 已 `banned` 的宿主用户再次签发宿主会话
- **THEN** 响应 `code=1200`

#### Scenario: host_user_id 过长
- **WHEN** `host_user_id` 为 129 字符
- **THEN** 响应 `code=1001`

### Requirement: 手机号按授权等级存储
`profile.phone` SHALL 仅在租户套餐 `auth_tier ≥ standard` 且值为合法 E.164 时写入 `mp_user.phone_e164`；`auth_tier = basic` 时 MUST 丢弃该字段且不报错；非法格式返回 `InvalidParams`（1001）。

#### Scenario: basic 套餐携带手机号
- **WHEN** basic 套餐租户的宿主以 `phone="+8619900000001"` 签发
- **THEN** 签发成功且 `mp_user.phone_e164` 为空

### Requirement: 宿主用户令牌格式与有效期
宿主会话令牌 SHALL 为 `mphu_` + base64url(32 字节)，服务端只存 SHA-256；有效期 = `min(ttl, 30 天)`，未给 `ttl` 时为 7 天；响应为 `{host_user_token, expires_at}`。

#### Scenario: 超长 ttl
- **WHEN** 请求 `ttl` 为 60 天
- **THEN** `expires_at` 为签发时刻 + 30 天

#### Scenario: 默认 ttl
- **WHEN** 请求不带 `ttl`
- **THEN** `expires_at` 为签发时刻 + 7 天

### Requirement: 宿主会话吊销
`dist.host_sessions.revoke{host_user_id}` SHALL 删除该用户在本宿主的全部宿主会话，把本宿主中绑定该用户的设备 `user_id` 置空，并执行撤销原因 R5：吊销这些设备上该用户的全部 refresh 族与 access token；MUST NOT 撤销 consent。

#### Scenario: 退出后再登录
- **WHEN** 宿主调用吊销后，SDK 用原设备会话访问 `oauth.session.me`
- **THEN** 响应 `code=3414`；用户重新签发宿主会话并建立设备会话后，原有 consent 记录 `revoked_at` 仍为空

### Requirement: 终端用户封禁联动
终端用户 `state` 变为 `banned` 或 `deleted` 时，系统 SHALL 在同一事务内执行撤销原因 R2：吊销该用户全部 refresh 族、access token 与设备会话，并清空其设备绑定；解除封禁 MUST NOT 恢复已吊销令牌。

#### Scenario: 封禁后设备会话
- **WHEN** 用户 U 被封禁
- **THEN** 5 秒内 U 的全部设备会话返回 `code=3414`，U 再次签发宿主会话返回 `code=1200`

### Requirement: 每租户 tenant_key
每个租户 SHALL 拥有一把 32 字节随机 `tenant_key`，以 KMS 信封加密存于 `tenants.tenant_key_enc`；租户首次需要派生时若该列为空，系统 MUST 以并发安全方式只生成一次；`tenant_key` 永不轮换。

#### Scenario: 并发首次派生
- **WHEN** 同一新租户上 10 个并发设备注册同时触发 `tenant_key` 生成
- **THEN** `tenant_key_enc` 只被写入一次，10 个请求得到的 `device_hash` 均基于同一密钥

#### Scenario: 不提供轮换
- **WHEN** 运维尝试通过任何管理接口或 CLI 轮换 `tenant_key`
- **THEN** 系统中不存在该操作，`tenant_key_enc` 保持不变

### Requirement: 派生域分隔
`device_hash`、`openid`、`unionid` SHALL 以同一 `tenant_key` 做 HMAC-SHA256，输入分别以 `"dev\0"`、`"oid\0"`、`"uid\0"` 为前缀；相同后续输入在不同前缀下 MUST 产生不同结果。

#### Scenario: 前缀隔离
- **WHEN** 以相同 `tenant_key` 与相同字节串 X 分别计算 `"dev\0" ‖ X` 与 `"oid\0" ‖ X` 的 HMAC
- **THEN** 两个结果不相等

### Requirement: openid 与 unionid 稳定派生
`openid` SHALL 为 `"o_" + base32(HMAC(tenant_key, "oid\0" ‖ user_id ‖ miniapp_id))` 截断到 26 字符，对 (租户, 小程序, 用户) 稳定且不可逆，首次使用时写入 `openid_mapping`；`unionid` 为 `"u_"` + 同法以 `"uid\0" ‖ user_id ‖ org_id` 派生，首次使用时写入 `unionid_mapping`。

#### Scenario: 稳定性
- **WHEN** 同一用户对同一小程序在不同时间、不同实例派生 openid
- **THEN** 结果相同且匹配 `^o_[A-Z2-7]{26}$`

#### Scenario: 小程序间不同
- **WHEN** 同一用户对同一组织下两个小程序派生 openid 与 unionid
- **THEN** 两个 openid 不同，两个 unionid 相同

#### Scenario: 反查表
- **WHEN** 首次为 (U, M) 派生 openid
- **THEN** `openid_mapping` 新增一行 `(U, M, openid)`，再次派生不新增行

### Requirement: 终端用户对外标识
终端用户对外 SHALL 只暴露 `user_ref = "mp_usr_" + Crockford base32(uuid)`；任何分发面或授权中心响应 MUST NOT 返回 `host_user_id` 以外的宿主原值或内部 uuid。

#### Scenario: 设备会话响应
- **WHEN** 绑定用户的设备会话签发成功
- **THEN** 响应 `user_ref` 以 `mp_usr_` 开头，响应体不含 `mp_user.id` 的 uuid 原文
