# BF-20261126-52 Wire2 状态推送未落库

RED 使用实际 Noise WebSocket 下发连续 `UpdateState`，SDK 等候三秒仍读不到状态条目。另一个 RED 把同一设备的旧版连接选为可推送主连接，网关向它定向发送了该 v2 更新。

SDK 的接收路由把 `UpdateState` 投递给认证设备同步。PTS 与 SEQ 在同一个实时包内按各自的已提交位置校验。有效的重复位置跳过，新位置必须连续。状态条目、消息和新游标在同一个存储批次提交。包内出现缺口或者写入失败时，SDK 从原游标请求差量，利用服务端按键合并的状态补齐。

定向及广播投递沿用信封能力和实时闸门。同一设备的 v2 主连接在同步闸门打开后接收 `UpdateState`，同设备旧版连接保留旧投递契约。

```sh
cargo test --locked -p mp-sdk-core --features im --test wire2_envelope_sync
cargo test --locked -p mp-im-protocol --features full --lib
```
