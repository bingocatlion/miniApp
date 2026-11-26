# BF-20261126-58 和 BF-20261126-59 · Wire2 指定私聊与指标接线

真实 SDK 调用 `messages.getPeerDialogs` 时收到的 `items` 为空。预期是已置顶私聊 `dm:11:30`，其顶层消息位置为 `9007199254741000`。按 `zymi-windows@8a8d18b` 服务端补充设计第 11.3 节加入 `state`、`items` 和 `has_more`，复用分页的账号快照和会话投影。在 Wire2 上验证同步闸门，最多处理 100 个请求项。重复对端只返回一份规范会话。过渡期保留既有草稿和旧消息使用的 `result`，旧版私聊消息按双方账号和宿主读取。

把同一个联合用例的仓储改为启用指标后的生产工厂产物时，首次置顶后查询 `im_state_counters` 得到 `NotFound`。`ObservedDialogRepository` 曾继承新方法的默认空结果，导致 RPC 走旧仓储分支。包装层现在转发列表、指定对端、单次置顶和重排，同时记录原有读写指标。仓储新增带默认实现的方法时，工厂中启用的装饰器需在验收中走实际调用路径。

```sh
cargo test --locked -p mp-server --features im --test im_send_atomic_postgres_test \
  --test message_envelope_sync_postgres_test -- --test-threads=1
cargo test --locked -p mp-im-protocol --features full --test message_envelope_contract_test
```
