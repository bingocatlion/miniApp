# F6 Harmony 与 Dart 应用凭据存储端口

共享 C ABI 将应用 OAuth 刷新凭据接入安全存储端口，复用命名空间与 `grants` 键。Harmony 直接复用宿主的 `HarmonySecureStorage`，Dart 提供异步的受保护存储接口，由宿主接入系统凭据库。Rust 工作池和 Dart isolate 按序交付存储操作。 [绑定设计](../detailed-design/sdk/bindings.md#dart-与-harmony-的应用凭据存储)

## 本机验收

- 基线的真实 Harmony N-API 在有效账号绑定后没有读取宿主凭据库，测试记录次数为 0，预期为 1。
- 接线后，实际 N-API 和 Dart isolate 经签名回环 Auth 校验，验证无效票据在存储读取前拒绝。有效账号绑定读取对应命名空间，退出清理同一记录。
- Dart 验证换账号清理旧凭据、解绑后旧应用句柄失效，以及 Wire2 远程清理暂时失败时仍完成本地删除。Harmony 验证普通关闭后，凭据记录的字节保持一致。C ABI 覆盖原始字节往返、无效 Base64 拒绝与删除后的空值。
- 原有 Harmony 与 Dart 原生账号通过隔离 Docker 的真实 Auth、PostgreSQL 和独立 Wire2 网关复验双向私聊与退出。

宿主存储合同用替身验证端口与生命周期，Rust 的刷新令牌持久化另有重启、轮换和异常回归。HarmonyOS NEXT Asset 实机、Dart 宿主系统凭据库、Android Keystore 和 iOS Keychain 仍待验证。 [Rust 端回执](TASK-SNAPSHOT-2026-12-03-f6-app-refresh-storage.md) [验收用例](../../sdk/bindings-harmony/napi/tests/app-session.mjs)

本机通过 20 项 N-API 和宿主合同、23 项共享 C ABI 实库单测、1 项 Dart 原生端口单测和 165 项 Dart 包测试。Dart 包有 26 项依赖旧原生环境的用例按条件跳过。

## 复验

在 macOS 使用本机 Dart、OpenSSL 3、Node 头文件和 TypeScript。将 `MP_TEST_DART_BIN` 与 `MP_TEST_DART_OPENSSL` 设为绝对路径。

```sh
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
(cd sdk/bindings-dart && "$MP_TEST_DART_BIN" pub get --offline)
cargo test --offline --locked -p mp-sdk-c-abi-core --no-default-features --features im
cargo build --offline --locked -p mp-sdk-harmony --no-default-features --features im
cargo rustc --offline --locked -p mp-sdk-dart-platform --lib -- -C strip=none -C link-arg=-Wl,-S
export MP_SDK_PLATFORM_LIB_PATH="$PWD/target/debug/libmp_sdk_dart_platform.dylib"
TSC="$PWD/node_modules/typescript/bin/tsc" MP_TEST_HARMONY_APPS=1 \
  sdk/bindings-harmony/scripts/test-napi-async-port.sh "$PWD/target/debug/libmp_sdk_harmony.a"
```
