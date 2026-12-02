# BF-20261129-99 · 平台推送令牌双库合同

此前 Scylla Wire2 用例使用协议侧登录会话。新合同用平台签名设备换取 OAuth 与 Wire2 凭据，授权始终由受限 PostgreSQL 提供。Wire2 网关通过仓储工厂选择 PostgreSQL 或真实 ScyllaDB 保存端点。两条路径共用登记、换绑、重复登记与退出断言。

两名宿主独立登记 FCM 端点。换绑清除旧端点，重试保留版本。断线退出只清理当前设备，另一宿主保留自己的端点。退出后旧句柄的登记返回 9010。

扩展共享夹具后，两项既有 WSS 用例在默认调试栈上溢出。增加的验收分支和 Scylla 初始化使用堆上的异步状态，保持原有用例和断言。

本地 PostgreSQL 合同可用测试服务器运行。双库版本可由仓库的临时服务脚本启动。

```sh
MP_TEST_ENV_SCYLLA=1 MP_TEST_ENV_NATS=0 scripts/migrate/test-env.sh run -- \
  cargo test --locked -p mp-server --features im,scylla-backend \
  --test im_platform_device_id_postgres_test -- \
  --exact should_rotate_and_clear_platform_push_tokens_in_scylla --nocapture
```

PostgreSQL 专项通过，回执为 `PLATFORM_PUSH_LIFECYCLE_PASS backend=Postgres hosts=2 rotations=1 logged_out=2`。默认合同组 23 项通过，6 项保留独立运行。启用 `im,scylla-backend` 的同一测试目标通过编译检查。Docker Engine 的本地 socket 无响应。

2026-12-02 在隔离的本机 ScyllaDB 5.4.9 虚拟机执行真实双库合同。PostgreSQL 仍负责平台授权，ScyllaDB 保存端点，回执为 `PLATFORM_PUSH_LIFECYCLE_PASS backend=Scylla hosts=2 rotations=1 logged_out=2`。单独复验 PostgreSQL 端点及 Dart FFI 也通过。 [双库与绑定回执](../gates/evidence/f6-local-push-6185a3a8/receipt.json)
