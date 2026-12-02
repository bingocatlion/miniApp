# F6 Web 宿主原生账号

生成的 Web SDK 增加 `requestNativeOtp`、`registerNativeAccount` 与 `loginNativeAccount`。宿主设置 `nativeAccount: true` 后复用 Rust 的匿名设备签发和账号绑定。WASM 导出提供验证码用途、联系地址类型及单一登录证明的 TypeScript 声明。浏览器边界验证输入，并返回脱敏的错误及原数字码。 [Web 用法](../detailed-design/sdk/bindings.md#web-原生账号)

旧 WASM 在实际 Chrome 报 `WASM host is missing requestNativeOtp`。重新生成后，Chrome 与 WebKit 分别完成 14 个回环请求。合同核对宿主 HMAC、WebCrypto 的 Ed25519 设备证明、匿名到已绑定会话的换发、1005 限流、1104 后的验证码登录，以及旧应用句柄在退出后失效。五类无效参数在发起网络请求前返回 1001。 [浏览器合同](../../sdk/platforms/web/browser/native-account-contract.mjs)

Swift 和 Kotlin/JVM 的已编译探针分别用同一个回环服务重跑成功。Web 宿主类型检查和构建通过，13 项单元测试通过。由现有本机 WASM 工具链生成带 IM 与独立宿主两个制品。

完整 `test:browser` 在 Chrome 与本机已安装的 WebKit 27.2 各通过 7 项，包含原生账号、映射账号刷新、81 个桥事件路由以及 IM 凭据拒绝与订阅恢复。

F6 4.7 继续跟踪原生宿主登录界面、其他语言平台和真实本地 Auth 的 SDK 联调。 [OpenSpec 条目](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
