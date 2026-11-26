# BF-20261126-43 SDK 协商 v2 后仍发送旧差量游标

SDK 在本地 WebSocket 上完成真实 Noise 握手，服务端选择 `im.envelope.v2`。RED 中读取请求得到 `from_state=None`，期望 PTS `2147483668`、SEQ `2147483688`、QTS `9007199254740993` 和日期 `2147483702`。

`ProtocolClientRpcTransport::has_negotiated_capability` 从当前已认证连接读取协商结果。协商后，SDK 使用 `updates.getState.sync_state` 和 `updates.getDifference.sync_state` 中的完整位置，并在差量请求填充 `from_state`。普通明文消息和页尾游标使用同一个本地存储批次提交。

本阶段接受覆盖连续 PTS 的明文消息页。混合状态或设备队列、缺少完整游标以及无法应用的页在本地写入之前返回错误。设备范围持久化、队列条目应用、重置恢复与实际服务端联调由 9.5 跟踪。

协商 v2 的连接若误把实时包送入旧应用入口，SDK 返回错误并保留完整位置。原生 SQLite 回归复现了以前会把 PTS `2147483651` 降为 `2147483647` 的路径。

本地 WebSocket 夹具验证接受、拒绝能力两种握手。当服务端拒绝能力时，请求按旧字段宽度发出。两组异常页验证 SQLite 保留原基线且没有写入页面里的消息。

```sh
cargo test --locked -p mp-sdk-core --features im --test wire2_envelope_sync
```
