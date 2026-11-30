# G4 双宿主验收校验预期 IM 网关

## 问题

G4 双宿主探针根据 Auth 签发的凭据连接 WSS。Auth 误配到另一个可用的网关时，回执无法证明本次收发通过指定环境。

## 实现

- `MpSdkBuilder::im_wire2_with_expected_gateway` 配置预期 WSS 地址。`AppSession.im()`、重连、续期和退出时的设备清理共用已有凭据地址校验。SDK 实例复用也比较此配置。
- G4 输入可传 `expectedEndpoint`。两个宿主都用这条约束建立应用会话。成功回执的 `verifiedEndpoint` 记录本次校验的地址。 [操作示例](../detailed-design/ops/deployment.md#33-双宿主-im-收发与重连验收)

## 验证

- SDK 回归先触发未实现桩。实现后真实 HTTP Auth 返还了有效凭据及错误 WSS 地址，`AppSession.im()` 返回配置错误，目标监听器收到 0 个 TCP 连接。同一存储根的 SDK 也拒绝复用配置了不同预期地址的实例。
- 原生 SDK 共 950 项通过。`wasm32-unknown-unknown` 的 `im,updates` feature 组合通过编译检查。
- PostgreSQL 17.12、Redis 与真实 WSS 下，兼容网关回执为 `01a22ed1-991c-76f0-84dc-d85369f570aa`。独立进程回执为 `01a22ed1-a72b-7574-832e-a646eb88be67`。两次均核对实际监听地址、在线位置 1–2、重连补齐位置 3–7 及 PTS 增量 5。 [双宿主合同](../../crates/mp-server/tests/im_platform_device_id_postgres_test.rs)
