# F6 Harmony 原生账号到独立 Wire2 网关

Harmony 宿主用 `native_account: true` 选择平台原生账号模式。共享 C ABI 使用 `mp_sdk_ffi_native_account_invoke` 接收发码、注册和登录请求。C++ 分发器沿用既有 Promise 完成逻辑。ArkTS 宿主从已绑定应用调用 `imWithConsent()`，缺少权限时由受信宿主通过 `PlatformConsentUi` 展示授权。Swift、Kotlin 和 Harmony 共用 Rust 核心的交互式 IM 入口。 [宿主接口](../detailed-design/sdk/bindings.md#harmony-原生账号)

## 本机验收

macOS Node 加载实际 N-API 和真实 Rust 库，执行宿主包装的 TypeScript 兼容版本。本机 `mp-server` 提供 Auth、分发及通知 worker，独立 `mp-im-gateway` 通过 WSS 提供 Wire2。PostgreSQL 17 和 Redis 运行在隔离 Docker 环境。

匿名设备使用有效票据绑定时返回 9011。通知 worker 投递注册验证码，注册后同一票据成功绑定。退出后用口令重新登录，混用口令及验证码时返回 1001。静默连接返回 3413，拒绝授权返回 9003，重新同意后建立 Wire2 会话。两端双向发送并校对两条提交回执、消息序号和作者。退出后旧句柄失效，服务端确认该账号授权已撤销，独立对端继续可用至其退出。 [本机验收用例](../../sdk/bindings-ffi/tests/native-account/harmony-fixture.mjs)

## 复验

从仓库根目录运行。需要本机 Node 头文件及 TypeScript 编译器。生成本工具链的静态库及服务端测试程序。

```sh
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
cargo build --offline --locked -p mp-sdk-harmony --no-default-features --features im
cargo build --offline --locked -p mp-im --features gateway-bin --bin mp-im-gateway
test_binary=$(
  cargo test --offline --locked -p mp-server --no-default-features \
    --features im,miniapp-sdk-oauth,miniapp-distribution,redis-cache \
    --test manifest_token_repository_postgres_contract_test --no-run --message-format=json \
    | jq -r 'select(.target.name == "manifest_token_repository_postgres_contract_test" and .executable != null) | .executable'
)
MP_TEST_HARMONY_NATIVE_ACCOUNT_TEST="$test_binary" \
MP_TEST_NATIVE_IM_GATEWAY_BIN="$PWD/target/debug/mp-im-gateway" \
MP_TEST_HARMONY_APPS=1 TSC="$PWD/node_modules/typescript/bin/tsc" \
  scripts/migrate/test-env.sh run -- bash sdk/bindings-harmony/scripts/test-napi-async-port.sh \
  "$PWD/target/debug/libmp_sdk_harmony.a"
```

通过时输出 `HARMONY_NATIVE_ACCOUNT_WIRE2_PASS consent=approved online=2 receipts=2 revoked_hosts=2`。HarmonyOS NEXT 的 ArkTS/Hvigor 产物、系统 UI 和设备运行仍待验收。F6 4.7 也继续跟踪 Dart 原生账号及物理设备。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
