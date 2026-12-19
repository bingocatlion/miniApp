# 小程序原生图片压缩桥接

实际启动票据上的 `MPMedia.compressImage` 曾返回 `9012 not_implemented`。原生桥现在先通过目录的票据、能力和路径检查，再使用同一票据建立的应用会话调用 `MediaClient`。Android 和 iOS 的 Dimina 初始化入口接收沙箱解析器，原生图片事件由共享目录标明平台范围。 [桥接协议](../detailed-design/sdk/ext-bridge-protocol.md#mpmedia-cmedia)

文件缺失按平台目录返回 `1600 error.file.not_found`。桥接返回固定的文件、授权和编码错误，保留请求 ID，省略实际路径、原始参数和底层诊断。本地回归读取产出的 WebP 并核对尺寸与透明通道，也验证未绑定票据、输入限额、目录逃逸、未知格式和关闭票据。 [实库合同](../../crates/mp-server/tests/support/native_account_virtual_files.rs)

Web 宿主验收使用启用了媒体模块的 WASM。在 Chrome 运行真实浏览器绑定，确认应用已获媒体能力时该原生入口仍返回 `not_compiled`。Android Dimina 适配器的旧测试夹具同步使用现有 `PlatformRequestFailure` 构造器，保留原来的错误归类断言。 [浏览器合同](../../sdk/platforms/web/browser/native-account-contract.mjs)
