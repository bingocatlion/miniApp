# F6 7.2 小程序视频合成接入

小程序 `sdk.media.compose` 和原生 `MediaClient.composeVideoJson` 使用同一个应用视频任务入口。宿主可在构建前注入合成处理器。SDK 从当前票据有权读取的文件引用下载素材，转发时间线，检查任务输出并清理暂存文件。成功时返回应用临时目录里的虚拟路径。 [绑定与示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用视频合成) [小程序示例](../detailed-design/sdk/miniapp-js-api.md#7-mpmedia)

本机 Docker 签名合同通过 28 项，保留 5 项既有跳过。应用通过 PostgreSQL、Redis 和 MinIO 的本地测试栈发布文件并签名下载，可注入的测试处理器核对时间线和暂存素材。Rust 核心、桥接和设备会话通过 283 项，保留 2 项既有跳过。UniFFI 单测与生成合同通过 93 项，小程序 JS 通过 28 项及类型检查。Chrome 经 Dimina Worker 和 WASM 宿主验收 81 个桥事件。 [实库合同](../../crates/mp-server/tests/support/native_account_files.rs) [问题记录](../bugfix/BugFix-20261205-native-video-composition.md)

F6 保持 57/73。7.2 继续跟踪 iOS 和 Android 默认宿主的实际裁切、图层及音轨渲染，以及其余宿主端口。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
