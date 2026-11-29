# BF-20261129-82 · SDK 证书端点登记

## 复现

真实 Auth 和 Wire2 网关支持设备证书及 `p2p.peerRegister`，但绑定应用不能通过 SDK 完成证书签发、设备签名及端点登记。

## 修复

新增原生 `AppSession::register_p2p_endpoint`。SDK 核对票据能力、当前通道身份和平台回执，通过同一设备签名端口签署端点。网关验证并持久化端点和证书。租户停用 P2P 时，普通 IM 可以继续连接，登记返回 9012。

## 验证

从绑定应用经过真实 OAuth、PG17 和 WSS 登记端点。验证篡改签名返回 2、原数据库行保留、有效重登写入新证书、停用后拒绝登记且普通 IM 保持在线。正式预发、对等端握手和移动绑定由后续任务验收。 [本地集成合同](../../crates/mp-server/tests/im_platform_device_id_postgres_test.rs)

原生 `im,p2p` 的 35 项绑定、KV 与 OAuth 合同均通过。PG17/WSS 断链用例继续补齐五条离线消息，PTS 增量为 5。
