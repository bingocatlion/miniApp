# BF-20261126-48 Wire2 v2 文本私聊离线差量被拒绝

服务端在 `getDifference.other_updates` 返回 `UpdateMessage(StoredMessage)`。RED 通过真实 Noise 握手请求该页，SDK 返回 `envelope v2 difference is outside the supported plain-message page contract`。此前校验只接受 `new_messages` 中的旧投影。

SDK 复用实时 PUSH 的私聊信封映射，以显式 PTS 和旧投影的顺序重组整页。只有合法且连续的 PTS 才能提交。在账号提交锁内，已经被实时推送覆盖的位置跳过，剩余消息、会话、历史缺口和设备游标在一个批次提交。v2 分片直接使用完整 `sync_state` 请求下一页。

真实 WebSocket Noise 与 SQLite 验证会话消息编号 `9007199254740999`、混合分片续拉、两台设备在同一数据库中重复获取时未读只增加一次、异常 PTS 拒绝以及游标写入失败后整页回滚。宿主启用时的缓存重建与旧投影编号隔离仍按 F5 9.5 跟踪。

```sh
cargo test --locked -p mp-sdk-core --features im --test wire2_envelope_sync
```
