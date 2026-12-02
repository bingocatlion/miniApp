# F6 Dart 原生账号到独立 Wire2 网关

Dart `MpSdk.create` 在独立 isolate 初始化 Foundation。宿主保留 Ed25519 签名和授权回调，Rust 通过编号投递端口请求。共享 C ABI 完成设备挑战、注册、登录、票据绑定和 IM 授权。SDK 等待差量及首个会话快照后报告 `caught_up`。 [详细设计](../detailed-design/sdk/bindings.md#dart-原生账号)

## 本机验收

实际 Dart VM 加载 macOS ARM64 平台库，与本机 `mp-server`、通知 worker 和独立 `mp-im-gateway` 联调。隔离 Docker 运行 PostgreSQL 17 与 Redis。用例验证注册验证码实投、注册后复用原票据、口令登录、拒绝授权后重试、双向文本私聊、提交回执与历史读取。退出后验证发码冷却，并用实投验证码登录同一账号。PG 回读确认三条验证码消费、两条消息与作者，以及退出后设备和 IM 授权撤销。连续关闭共享同一 Future。 [Dart 用例](../../sdk/bindings-dart/tool/native_account_wire2_smoke.dart)

本阶段覆盖本机 Dart 和 PLAIN 私聊。Flutter 宿主界面、移动制品和真机、旧 Dart ABI 迁移及映射账号缓存端口仍待跟进。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)

SDK IM 同步单测 313 项通过，保留 2 项已有忽略。Dart 包 165 项通过，26 项旧原生环境用例按自身条件跳过。Dart 平台实库合同、两项 Rust 实库合同和 Dart 原生端口并发测试均通过。macOS 平台库对外定义 26 个 `mp_sdk_ffi_*` 符号，三个管理面路径均零命中。

## 复验

从仓库根目录运行，确保 Dart 工具链、OpenSSL 3、Docker 和现有离线依赖可用。macOS 构建使用 Apple 链接器裁剪，避免 Rust 后置裁剪的 Mach-O 兼容问题。

```sh
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
# 将 MP_TEST_DART_BIN 和 MP_TEST_DART_OPENSSL 设为本机工具的绝对路径
(cd sdk/bindings-dart && "$MP_TEST_DART_BIN" pub get --offline)
cargo rustc --offline --locked -p mp-sdk-dart-platform --lib -- -C strip=none -C link-arg=-Wl,-S
export MP_SDK_PLATFORM_LIB_PATH="$PWD/target/debug/libmp_sdk_dart_platform.dylib"
"$MP_TEST_DART_BIN" sdk/bindings-dart/tool/platform_host_surface_smoke.dart "$MP_SDK_PLATFORM_LIB_PATH"
python3 scripts/ci/verify_native_sdk_surface.py "$MP_SDK_PLATFORM_LIB_PATH"
cargo build --offline --locked -p mp-im --features gateway-bin --bin mp-im-gateway
export MP_TEST_NATIVE_IM_GATEWAY_BIN="$PWD/target/debug/mp-im-gateway"
test_binary=$(
  cargo test --offline --locked -p mp-server --no-default-features \
    --features im,miniapp-sdk-oauth,miniapp-distribution,redis-cache \
    --test manifest_token_repository_postgres_contract_test --no-run --message-format=json \
    | jq -r 'select(.target.name == "manifest_token_repository_postgres_contract_test" and .executable != null) | .executable'
)
scripts/migrate/test-env.sh run -- scripts/test/run-cargo-test-strict.sh --label f6-dart-account-wire2 -- \
  "$test_binary" native_account_live::wire2::should_exchange_wire2_messages_after_dart_native_account_login \
  --include-ignored --exact --nocapture
```

通过时输出 `DART_NATIVE_ACCOUNT_WIRE2_PASS consent=approved online=2 receipts=2 revoked_hosts=2`。
