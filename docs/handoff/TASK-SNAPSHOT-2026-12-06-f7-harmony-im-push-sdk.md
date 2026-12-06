# Harmony SDK 普通私聊通知接口

Harmony 的 `AppImClient` 通过现有 N-API 异步调用登记系统 Push token、解析普通私聊通知引用。共享 C ABI 在当前绑定的应用会话内调用 Rust SDK，沿用 Wire2 的账号、设备和会话授权。对端 ID 以十进制字符串返回，保留 64 位精度。 [接口与样例](../detailed-design/sdk/bindings.md#宿主私聊)

新增合同先用旧版 SDK 运行，双账号在线互发及五条离线补齐通过，随后通知接口可用性断言失败。新库通过 macOS Node N-API、真实 Auth、Wire2 和隔离 Docker PostgreSQL 验证。已提交的通知引用返回会话对端，未知引用返回空，错误种类和登出后调用被拒绝。同一账号在库中登记并轮换类型 13 的设备 token，登出后登记清空。19 项 N-API 与包装层回归通过。 [本机回执](../gates/evidence/f7-local-harmony-im-push-sdk-20261206/receipt.json)

F7 12.3 和 F6 12.2 继续跟踪宿主系统通知与三端送达。此阶段验收覆盖 Harmony SDK 的入口、授权与持久化。
