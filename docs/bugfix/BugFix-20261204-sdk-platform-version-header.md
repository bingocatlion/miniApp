# 平台 SDK 运行时版本头

签名 POST 原先由调用方添加 `X-SDK-Version`。授权中心的资料 GET 和撤销授权 DELETE 走相同的传输对象，调用入口没有设置版本头。原生回环回归在 `GET /oauth2/userinfo` 捕获到缺失值，期望为 Cargo 的 `0.1.0`。

原生平台 HTTP 客户端为分发和 Auth 端点设置统一的默认版本头，浏览器传输在 Fetch 请求上设置同一版本。签名主体仍按原方法、路径、时间戳和正文计算。Wire2 凭据兑换复用核心版本常量。

原生回环合同分别校验签名 POST、资料 GET、应用授权 DELETE 与 Wire2 凭据 POST。启用 IM 的 SDK 单测通过 903 项、沿用既有配置跳过 6 项。设备会话和 IM 凭据回归分别通过 41 项和 3 项。Chrome 和 WebKit 加载本次构建的 WASM，各捕获 14 个账号链路 HTTP 请求，版本均为 `0.1.0`，与 WASM 的 `sdk_version()` 和宿主 npm 清单相同。

```sh
CARGO_NET_OFFLINE=true cargo test --locked -p mp-sdk-core --features im \
  --lib --test platform_device_session --test im_credential_exchange
MP_TEST_WASM_HOST_PKG=/absolute/path/to/wasm-pkg \
  node --test sdk/platforms/web/browser/native-account-contract.mjs
```

macOS 上的 WASM 编译使用 LLVM 的 `clang`、`llvm-ar` 与 `llvm-ranlib`。遇到 `ring` 未定义符号时可复用现有构建排查记录。 [WASM 归档排查](BugFix-20261128-wasm-host-browser.md)
