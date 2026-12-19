# 原生应用会话的沙箱图片压缩

生成验收复现 `Swift missing func media() throws`。`AppSession.media()` 现在检查票据的 `media` 能力，并由 SDK 自有执行器调度图片压缩。路径使用已有 Dimina 沙箱校验，输出通过反向映射后才保留。输出文件名由 SDK 生成，格式可选择 JPEG、PNG 或 WebP。 [接口和示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用图片压缩)

解码按内容识别格式，限制文件字节数、主轴尺寸和像素数，再按读取到的方向等比缩放。JPEG 使用有损质量参数，PNG 和 WebP 使用无损编码。PNG 和 JPEG 的编码逻辑和原有本地媒体缓存共用。

本地合同用真实启动票据压缩同一张带透明度的 PNG，读回三种输出的签名、尺寸、字节数和可用透明通道。测试还覆盖输入保持原样、无效选项、无效图片、超限、目录逃逸、反向映射失败时清理临时文件，以及解绑后的拒绝。 [实库合同](../../crates/mp-server/tests/support/native_account_virtual_files.rs)
