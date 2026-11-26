# BF-20261126-26 v2 连接在首次同步前收到实时推送

真实 Noise 握手完成后，已认证且角色为 Normal 的 v2 连接在同步前就收到了加密推送。设备和用户广播也只检查角色。

- 新 v2 连接的实时闸门从关闭开始。`getState` 在读取游标前打开。`getDifference` 经独立事务确认当前授权有基线后打开，再建立差量的只读快照。旧客户端按既有角色投递。
- 快照顺序避免了基线检查期间的消息缺口。PG17 先阻塞基线读取，再提交 QTS `4294967321`。此时闸门关闭。放行后续差量快照后实际返回该位置。
- 测试也覆盖读取游标期间的加密推送、无基线的 428、同设备其他连接隔离，以及按设备和宿主广播的出站检查。

```sh
DATABASE_URL="$TEST_PG_URL" cargo test --locked -p mp-server --features im,redis-cache \
  --test message_envelope_sync_postgres_test \
  v2_push_gate_opens_after_baseline_check_and_before_the_cursor_snapshot -- --exact
```
