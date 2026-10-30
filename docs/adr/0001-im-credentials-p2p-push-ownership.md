---
status: accepted
date: 2026-10-30
contracts: [api/catalog.md, db/schema.md, _conventions/ids-time-config.md]
changes: [f3-identity-base, f5-im-p2p-runtime]
---
# ADR-0001 IM 凭据设备会话路径、服务端 P2P 保留、推送凭据归属

- 状态：已接受（2026-10-30）
- 来源：OpenSpec `f5-im-p2p-runtime` 的 specs / design 编写中发现的三处契约冲突

## 背景

基座版 F 已定：IM 与 P2P 运行态端到端可用，且使用最终平台身份。冻结的契约有三处与此冲突：

1. `oauth.im.credentials` 只接受带 `im.session` scope 的用户 token，且没有定义响应字段。用户 token 依赖 OAuth 同意流程，该流程在 MVP3 才交付，F 的闸口 G4 因此无法达成。
2. `migration/backend-copy-plan.md` 与 `services/mp-im.md` 把服务端 P2P 代码、迁移与测试标为删除，与“P2P 在 F 运行态可用”冲突。上游 `p2p_peers`、`p2p_mailbox_items` 两张表在 public schema 且没有 `tenant_id`。
3. `tenant.host_apps.push_credentials.*` 在模块文档中归 `mp-identity`，但推送通道只在 IM 中使用。

## 决定

1. `oauth.im.credentials` 接受两种认证：`Authorization: Device mpdv_…`（设备会话已绑定 `mp_user`，F 主路径），或 `Bearer mpat_`（scope 含 `im.session`，MVP3 起）。响应 `{protocol_token, expires_in, im_app_id, im_user_id, im_device_id, endpoint, wire_major, server_static_key}`。`protocol_token` 为 JWT，`aud=mp-im`，独立密钥 `JWT_SECRET_IM`（KMS 信封），TTL 900 秒。
2. 服务端 P2P 代码、迁移与测试保留，归入 feature `im`（不新增服务端 `p2p` feature）。新增迁移在 `ab_im` 下重建 `p2p_peers`、`p2p_mailbox_items`，加 `tenant_id uuid NOT NULL` 与 RLS（沿用 `ab_im_rls` 模板）。
3. `tenant.host_apps.push_credentials.*` 的实现归 `mp-im`（OpenSpec `f5`），`f3` 不实现。
4. 新增派生与前缀：IM 设备号 `im_device_id = HMAC(tenant_key, "imdev\0" ‖ device_key_id)` 截断；配置项 `JWT_SECRET_IM`、`IM_CREDENTIAL_TTL_SECS`（默认 900）；运维命令 `mp-server im enable-host <host_ref>`。推送载荷不携带消息正文。

## 被否决的方案

- 保留上游 `auth.login`，由 SDK 代填账号：留下第二套账号，违背“最终平台身份”决策。
- 把 OAuth 同意流程提前到 F：显著扩大 F 范围，且 IM 凭据并不需要用户同意（设备会话已代表用户）。
- 新增服务端 `p2p` feature：P2P 信令依赖 IM 协议服务，单独开关没有可用组合。

## 影响的契约

- `api/catalog.md` §7 `oauth.im.credentials`。
- `db/schema.md` §0（0100+ 段增加 `ab_im_p2p`）。
- `_conventions/ids-time-config.md` §1、§3。
- `migration/backend-copy-plan.md` 与 `services/mp-im.md` 中 P2P 删除条目改为保留；`services/mp-server.md` 归属表中 push_credentials 改归 mp-im。

## 影响的 change

- `f5-im-p2p-runtime`：任务 1.3 改为“按本 ADR 再生成 catalog 并通过漂移检查”。
- `f3-identity-base`：不实现推送凭据接口。
