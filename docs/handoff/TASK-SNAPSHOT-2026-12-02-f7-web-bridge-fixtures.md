# F7 9.3 Web 桥接夹具

使用现有 WASM、小程序编译包和 Chrome 158，本机回归 5 项通过。主机切片仍跑 81 个目录事件，另用 IM 切片在实际 Dimina Worker 调用四个组事件。每个事件都核对有效票据的 9012、错配票据的 1302，以及完整结构化错误体。BR-10 继续验证 3801、一次 9015 和重订阅恢复。 [Chrome 回执](../gates/evidence/f7-local-web-bridge-groups-3f76a6d9/receipt.json)

9.3 保持开放。`MPAuth.authorize` 的真实用户拒绝 9003 和无效 scope 3412 需要可用的开发者授权流。当前桥处理器标记 `implemented:false`，服务端 `/oauth2/authorize` 仅接受 `<app_id>.sdk`，`/oauth2/authorize:consent` 仍待接入运行路由。 [桥接事件](../../sdk/core/src/bridge/events.rs) [服务端授权](../../crates/mp-server/src/surfaces/sdk_authorize.rs)

下一阶段需先接入开发者 `<app_id>` 的 PKCE 发码和同意决策。Web 宿主使用同一份启动票据和设备绑定调用实际授权流程，浏览器再验证拒绝和非法 scope 的完整错误体，并检查拒绝后未发码。

同意端点的契约已同步到 Rust、TypeScript 与 OpenAPI。批准带实际授权范围，拒绝仅带状态。同意引用已归为日志 D 类。290 项 Rust 与 53 项 Node 契约测试通过。运行路由、开发者授权码兑换和宿主同意界面仍待接入。 [契约 ADR](../adr/0010-oauth-consent-response.md) · [回归记录](../bugfix/BugFix-20261202-oauth-consent-contract.md)

Redis 原子比较删除已通过本机 Redis 验证，并接入设备挑战。Auth 完整类型检查触发磁盘保护线，设备挑战 HTTP 回归待验。开发者授权还需要保存 Host Key 的签发环境。当前设备会话查询只返回租户、宿主、设备、用户、宿主会话和时间字段，缺少 sandbox 策略要求的环境来源。 [缓存回归](../bugfix/BugFix-20261202-oauth-bound-cache-consumption.md) · [会话仓库](../../crates/mp-server/src/repository/diesel_impl/device_session.rs)
