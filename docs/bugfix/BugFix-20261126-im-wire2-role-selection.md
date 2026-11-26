# BF-20261126-27 v2 媒体连接在认证时被固定为主连接

正式 WebSocket 完成 Noise 握手和 msg3 认证后，v2 连接立即成为 `Normal`。带 `invokeWithoutUpdates` 的首个文件请求因此无法选择 `FileTransferOnly`。后续联调还发现媒体连接能通过流式入口调用非文件方法。

- v2 认证绑定以 `Pending` 登记。注册表在同一写锁内选定并返回当前角色。`invokeWithoutUpdates` 文件 RPC 选择 `FileTransferOnly`，普通非文件 RPC 选择 `Normal`。后续冲突请求返回 403。
- 流式入口复用普通分发的角色检查，连接管理器同步注册表中的实际角色。旧版连接继续在认证后以 `Normal` 登记。
- Actix WebSocket 联调在真实 Noise 和认证后，分别以文件 RPC 与非文件流触发角色选择，并验证 403 及旧客户端行为。

```sh
DATABASE_URL="$TEST_PG_URL" cargo test --locked -p mp-server --features im,redis-cache \
  --lib test_ws_v2_auth_defers_role_selection_until_the_first_rpc
```
