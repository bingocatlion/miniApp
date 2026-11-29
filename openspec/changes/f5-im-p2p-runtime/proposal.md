# Proposal

## Why

已定决策：基座版 F 内 IM 与 P2P 要运行态端到端可用，而不只是编译通过。上游 `messaging/`、`updates/`、`im-protocol` 约 22 万行，已有协议服务与同步实现，但使用自有账号体系。本 change 把它们迁入并接到平台身份（f3）上，使 MVP5 只需做 IM 的产品化。

## What Changes

- 迁入 `crates/backend/src/messaging`、`updates`、`cluster`、`crates/im-protocol`（wire2 Noise_XK）与 `ab_im` 迁移，全部在 feature `im` 下；移植上游 24 个 IM / updates / 推送测试并全绿。
- 运行态：交付可独立构建和部署的 IM 网关，继续使用 8081、Redis 集群、Updates 同步、事件总线及 PostgreSQL 协议存储（ScyllaDB 保持可选）。迁移期间 `MP_ROLE=im` 提供现有网关入口。
- 协议边界：保留 `im.protocol` 的 IM 定义与生成入口。后续小程序 Wire2 业务类型和 RPC 在 `mp-im-protocol` 下使用独立目录、protobuf package 和描述符。
- IM 身份：`tenant_app_id_mappings` 映射到 `host_app`，IM 账号由 `mp_user` 派生；`oauth.im.credentials` 用设备会话或用户 token 换取协议连接凭据。不保留上游独立注册登录入口。
- 推送：APNs / FCM / Harmony Push 三通道，凭据存 `mp_identity.push_credential`，离线推送端到端送达。
- P2P：信令经 IM 协议服务；设备证书（f3）双向认证；发现、直连、邮箱同步运行态可用。
- 接入 zymi-windows 消息信封 v2 补充设计。先追加兼容的 wire 定义，再接入设备同步与明文收发，完成客户端兼容验证后按宿主启用。E2EE 信封形状纳入协议，密钥管理和加密收发仍由后续能力交付。

泳道与工期：BE3 第 1–14 周；第 11–14 周与 C1 联调。闸口 G3（IM 协议服务可连）、G4（两个宿主用户经平台身份完成 IM 收发、推送送达、P2P 直连）。

前置条件：G3 前备齐 APNs、FCM、Harmony 推送开发者账号与测试设备。

不在范围：客服会话产品、审核、租户 IM 配额、运营实时窗、群组和 E2EE 运行态（MVP5）。

## Capabilities

### New Capabilities
- `im/messaging-runtime`：协议连接、身份映射、消息收发、同步与多实例集群行为。
- `im/push-delivery`：离线推送通道、凭据管理与送达保证。
- `p2p/peer-connectivity`：设备发现、信令、证书认证、直连与邮箱同步。

### Modified Capabilities

（无）

## Impact

- 代码：`crates/mp-im-protocol`、`crates/mp-im`、独立 IM 网关入口与现有 `mp-server` 宿主适配。
- 依赖：Redis 必选；推送服务外部账号。
- 依赖 f2（框架与迁移）、f3（设备会话、mp_user、设备证书）；与 f6 的 SDK im / p2p 模块联调。
