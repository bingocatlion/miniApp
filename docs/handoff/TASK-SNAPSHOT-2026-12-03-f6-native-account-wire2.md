# F6 原生账号登录到独立 Wire2 网关

## 本地验收

实际 `mp-server` 负责 Auth、分发和通知 worker。独立的 `mp-im-gateway` 在回环 WSS 上提供 Wire2 v2。两个进程使用不同的受限登录连接 Docker PostgreSQL 17，共用隔离 Redis 命名空间。Auth 通过本地 KMS 解封 IM 签名密钥。SDK 子进程临时信任本次 WSS 证书。

测试使用两个独立 Rust SDK 实例和各自的 Ed25519 设备签名密钥、X25519 Wire2 密钥及存储目录。实际通知 worker 投递两枚验证码，两人分别注册。发送方退出后，以同一 SDK 实例走口令登录并复用匿名绑定返回 9011 的启动票据。两端在同意 `im.session` 前均返回 3413，同意后通过真实 OAuth 和 `oauth.im.credentials` 建立 Wire2 会话。

双向私聊核对两条消息的会话序号、文本和作者、各端收到的发送回显与对端事件，以及发送方提交回执。数据库核对两枚已消费验证码、两项同意和两条已提交消息。

两端依次退出。网关使用的授权查询确认，先退出的账号失去 Wire2 访问权，另一账号持续有效，直到它也退出。两边的旧 IM 句柄和订阅都结束，服务端解除设备绑定并撤销设备会话。网关同时核验 OAuth 访问授权和配对的设备会话，撤销设备会话会使原 Wire2 授权失效。 [集成合同](../../crates/mp-server/tests/support/native_account_wire2.rs)

## 复验

从仓库根目录运行。先构建同一版本的独立网关，避免本机旧二进制与当前迁移集合不一致。

```sh
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
cargo build --offline --locked -p mp-im --features gateway-bin --bin mp-im-gateway

MP_TEST_NATIVE_IM_GATEWAY_BIN="$PWD/target/debug/mp-im-gateway" \
  scripts/migrate/test-env.sh run -- cargo test --offline --locked -p mp-server \
  --no-default-features --features im,miniapp-sdk-oauth,miniapp-distribution,redis-cache \
  --test manifest_token_repository_postgres_contract_test -- \
  native_account_live::wire2::should_exchange_wire2_messages_after_native_account_login \
  --include-ignored --exact --nocapture
```

成功回执为 `NATIVE_ACCOUNT_WIRE2_PASS users=2 online=2 receipts=2 revoked_hosts=2`。同一分发凭据合同的 17 项默认测试通过。其余宿主专项合同需各自的编译产物和运行时。

F6 4.7 继续跟踪移动端原生登录到 Wire2 的连续链路、物理设备和其余语言绑定。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
