# BF-20261127-64 · 浏览器 WASM 设备令牌生命周期

## 复现

Chrome 加载由 wasm-bindgen 生成的 Web 模块。两个账号通过真实 Wire2 完成初始化后，调用 `registerPushToken` 失败，报错 `client.registerPushToken is not a function`。

## 实现

Web `MessagingClient` 通过本实例的认证会话调用 SDK core 的宿主推送 API，导出 `ImPushTokenProvider`、`registerPushToken` 和 `onHostLogout`。退出先解绑当前账号，然后撤销授权并关闭连接。关闭时按客户端实例核对兼容运行时的归属，保留其他账号正在使用的连接。

## 验证

Chrome 经真实 Wire2 v2 在受限 PostgreSQL 上验证共享令牌登记、用新令牌换绑、原令牌消失、逐账号退出和最后账号退出后的端点清理。两次退出均可重复调用。退出后的客户端要求重新认证后才能登记。Rust 原生绑定及实际 Dart 和浏览器均走同一核心推送 API。

PostgreSQL 两套 Wire2 回归共 32 例、RPC 清单合同 14 例及两个 TypeScript 声明入口的调用类型检查通过。

本地重跑时，先为 `mp-sdk-wasm` 构建 `wasm32-unknown-unknown`，再用 `wasm-bindgen --target web --out-name mp_sdk_wasm` 生成浏览器包。将 `MP_TEST_WASM_IM_WEB_PKG` 指向生成目录，在受限 PostgreSQL 环境运行 `im_send_atomic_postgres_test` 的 `should_unregister_rotated_push_token_via_sdk_before_wire2_logout`。可通过 `CHROME` 指定浏览器可执行文件。
