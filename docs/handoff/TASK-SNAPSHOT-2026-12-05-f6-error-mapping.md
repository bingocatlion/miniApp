# F6 5.2 SDK 服务端错误映射

`gen-sdk.mjs` 从错误码词典生成 Rust 和 JSON 错误表。宿主签名请求、应用令牌与 IM 凭据交换共用解码。Rust 通过 `SdkError::as_platform_error()` 读取服务端记录。恢复类别 R0–R4 来自词典，请求按各自重放条件使用类别。 [接入示例](../detailed-design/sdk/mp-sdk-core.md#9-错误类型与-error-codesmd-映射)

OAuth 只返回 `invalid_grant` 时，回归用例在修复前得到网络错误码 1000，修复后得到 3411。SC-07 逐码验证 75 个列出的服务端错误码和 7 个校验码区间成员，并核对本地化键、可重试标志和类别。令牌解码覆盖 6 个标准错误名。IM 凭据回环 HTTP 返回 `slow_down` 后，原生错误转换保留 1005、R2 和请求 ID。 [问题记录](../bugfix/BugFix-20261205-sdk-oauth-error-mapping.md)

SDK 默认库测试通过 213 项，另有 2 项既有忽略。`im,p2p` 库测试与三个原生集成测试共通过 963 项，另有 6 项既有忽略。契约生成器测试通过 56 项，生成产物无漂移。原生 UniFFI 的 P2P 配置和 C ABI 的 IM 配置均通过编译检查。WASM Host 的 IM 与 IndexedDB 组合通过编译检查，仍有一条既有的 `js_sys::Object::has_own_property` 弃用提示。

F6 5.1 的错误类型及 UniFFI 统一、F6 5.3 的本地 9xxx 错误和三语验收仍在任务清单中。 [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)

```sh
node --test scripts/contract/*.test.mjs
node scripts/gen-sdk.mjs --check
cargo test --locked -p mp-sdk-core --lib
cargo test --locked -p mp-sdk-core --features im,p2p \
  --lib --test platform_foundation --test platform_device_session --test im_credential_exchange
cargo check --locked -p mp-sdk-ffi --features p2p
cargo check --locked -p mp-sdk-c-abi-core --no-default-features --features im
cargo check --locked --target wasm32-unknown-unknown -p mp-sdk-wasm \
  --no-default-features --features host,im,client-storage-indexeddb
```
