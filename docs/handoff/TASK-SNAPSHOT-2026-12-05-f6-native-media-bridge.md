# F6 / F7 小程序原生图片压缩桥接

`sdk.media.compressImage` 已通过 `MPMedia.compressImage` 接到原生 `MediaClient`。Android 和 iOS 的 Dimina 适配器可在初始化时注入应用沙箱解析器。桥检查启动票据、应用绑定、媒体能力和文件归属，返回新图片的虚拟路径、尺寸和字节数。 [桥接协议与配置](../detailed-design/sdk/ext-bridge-protocol.md#mpmedia-cmedia)

本地 Docker 套件通过 24 项，保留 5 项既有跳过。新合同以真实签名票据调用原生桥，读回 WebP 并核对尺寸及透明通道。用例还检查未绑定、文件缺失 1600、非法路径 1103、超限 1304、格式不支持 9016 和关闭票据 1302，失败回执保留请求 ID。 [实库合同](../../crates/mp-server/tests/support/native_account_virtual_files.rs)

Rust 桥接合同 16 项、共享事件目录 6 项和小程序 JavaScript SDK 28 项通过。Android Dimina Release 单测通过 18 项，iOS 适配器用本机 Dimina 1.8.0 源码通过模拟器目标构建。Chrome 通过实际 WASM 合同，确认媒体模块启用时，该原生入口仍受到 Web 平台门控。 [浏览器合同](../../sdk/platforms/web/browser/native-account-contract.mjs)

F6 为 57/73。Web 图片处理、平台视频编码器以及媒体任务提交、查询和取消继续跟踪。 [F6 OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
