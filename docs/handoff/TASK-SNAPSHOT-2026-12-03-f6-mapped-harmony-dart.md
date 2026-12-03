# F6 Harmony 与 Dart 映射账号

Harmony 的 N-API 和 Dart isolate 复用共享 C ABI 的映射账号提供者。票据校验后从受信宿主获取内存缓存。Auth 以 3414 拒绝凭据时，由宿主刷新并将新令牌交回 SDK 验证。SDK 支持同账号继续工作，账号发生变化时吊销旧票据和句柄。 [宿主 API](../detailed-design/sdk/bindings.md#dart-与-harmony-映射账号)

## 本机验收

旧 Harmony 动态模块在新用例上实测返回 1000，预期为空缓存错误 9011。接通端口后，实际 Rust 库和 N-API、Dart VM 使用同一回环 Auth 合同验证设备签名和以下行为。

- 无效票据返回 1302，缓存读取次数为零。有效票据缓存为空时返回 9011，随后可用缓存绑定。Harmony 另验显式令牌跳过缓存。
- IM 发起时，过期设备会话续期收到 3414。宿主收到一次带原因的通知，通知的 Promise/Future 拒绝得到处理。
- 同账号换新后，原应用句柄保留。实际 OAuth 授权发出的设备会话已更新，测试服务返回预期的 `consent_required`。
- 换账号返回 3414，旧绑定访问返回 9010，旧票据返回 1302。

本阶段的映射授权服务为本地回环合同，Harmony 用 Node 加载真实 N-API。Flutter 宿主界面、HarmonyOS NEXT ArkTS 构建与真机验收继续跟踪。 [合同用例](../../sdk/bindings-harmony/napi/tests/app-session.mjs) [Dart 探针](../../sdk/bindings-dart/tool/mapped_host_smoke.dart)

本机通过 18 项 N-API 与包装层合同、32 项 SDK 设备会话合同和 165 项 Dart 包测试。Dart 包保留 26 项依赖旧原生环境的条件跳过。WASM 目标编译检查通过。Dart 与 Harmony 同次构建的产物还使用隔离 Docker 的 PostgreSQL 17、Redis、真实 Auth 和独立 Wire2 网关，分别复验了原生账号注册、授权、双向私聊及退出撤销。

## 复验

在 macOS 从仓库根目录执行。需要 Dart、OpenSSL 3、Node 头文件和 TypeScript。将 `MP_TEST_DART_BIN` 与 `MP_TEST_DART_OPENSSL` 设置为本机工具的绝对路径。

```sh
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
(cd sdk/bindings-dart && "$MP_TEST_DART_BIN" pub get --offline)
cargo build --offline --locked -p mp-sdk-harmony --no-default-features --features im
cargo rustc --offline --locked -p mp-sdk-dart-platform --lib -- -C strip=none -C link-arg=-Wl,-S
export MP_SDK_PLATFORM_LIB_PATH="$PWD/target/debug/libmp_sdk_dart_platform.dylib"
TSC="$PWD/node_modules/typescript/bin/tsc" MP_TEST_HARMONY_APPS=1 \
  sdk/bindings-harmony/scripts/test-napi-async-port.sh "$PWD/target/debug/libmp_sdk_harmony.a"
```
