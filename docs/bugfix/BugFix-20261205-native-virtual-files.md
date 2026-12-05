# 原生 Dimina 沙箱路径解析

生成合同复现了 `Swift missing func setPathResolver(resolver: VirtualPathResolver)`。Rust 桥已有虚拟路径字面校验，Swift 和 Kotlin 还无法注入 Dimina 的应用沙箱映射。SDK 实例现在可以在启动前安装该映射，应用会话在回调前验证绑定、票据、能力和虚拟路径格式。

宿主在 SDK 阻塞工作线程返回应用沙箱和路径。SDK 校验真实文件属于该应用目录，检查反向映射能够回到同一个文件，并在返回前复核绑定及票据。该入口供可信宿主转换已存在的文件路径。 [绑定文档与示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用沙箱路径)

回归合同使用真实本地 Auth 和分发签发流程。用例核对自定义 URI 前缀、带空格名称的路径往返、越权路径和解析器误路由拒绝，以及权限不足和解绑后的回调限制。 [回归合同](../../crates/mp-server/tests/support/native_account_virtual_files.rs)
