# 独立网关的 RPC 频控与审计

独立网关直接把业务处理器注册到 Wire2 一元 RPC 服务。兼容网关在相同的业务层使用共享注册表。真实 WSS 合同中，旧独立网关额外处理了 61 次 `updates.getState`，触发预期拒绝的断言失败。

独立进程在启动监听前校验 27 个业务方法，并使用兼容网关的共享分发器。原有处理器仍提供超时和对异步取消的支持。注册表执行鉴权、滑动窗口频控和审计。默认每账号每个方法可在 60 秒窗口内调用 60 次，超限返回 429 和 `FLOOD_WAIT_*`。配置 `RATE_LIMIT_BACKEND=redis` 可通过相同 Redis 命名空间共享窗口。本地窗口的过期回收随独立进程关闭。

## 复验方式

独立 Auth 和双网关在 PostgreSQL 17.12 与 Redis 下分别以本机窗口和 Redis 窗口运行。两次均通过真实 WSS 收发、补齐、P2P 吊销和超限拒绝验证。Redis 模式观察到 33 个窗口键，两次都记录了 `RateLimited` 审计。兼容入口的本地双宿主 G4 合同在线收发两条、重连补齐五条。

```sh
cargo build --locked -p mp-im --features gateway-bin --bin mp-im-gateway
MP_TEST_STANDALONE_GATEWAY_BIN="$PWD/target/debug/mp-im-gateway" \
MP_TEST_STANDALONE_P2P=1 \
cargo test --locked -p mp-server --features im,redis-cache,mq-nats \
  --test im_platform_device_id_postgres_test -- \
  --exact standalone_process::standalone_delivery::should_deliver_and_catch_up_with_separate_auth_and_gateway_processes
```
