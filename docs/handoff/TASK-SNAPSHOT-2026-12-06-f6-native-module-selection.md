# F6 7.2 原生宿主模块选择

Swift 与 Kotlin 新增 `MpSdkBuilder.setModules`。宿主可以按实例选择 File、Media、Store、Request、Updates、IM 和 P2P。默认使用当前制品的模块集合，Auth 始终可用。首次构建成功后选择固定，桥注册返回实际启用的模块。关闭 IM 后跳过该实例的 Wire2 初始化。 [接口与示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的宿主模块选择) [问题记录](../bugfix/BugFix-20261206-native-module-selection.md)

无 IM 和标准 FFI 配置分别通过 95 项和 169 项测试，P2P 宿主合同 9 项、内核桥接与基础服务合同 24 项通过。本机 PostgreSQL 17 和 Redis 7 的两项合同验证默认配置直传与排队上传，以及宿主未启用 File 时有效文件票据仍返回 `9012`。 [实库合同](../../crates/mp-server/tests/support/native_account_files.rs)

Swift 经静态库运行，验证仅选择 File 时桥注册 `MPAuth` 与 `MPFile`，然后正常关闭。Android Kotlin 示例通过 Release 编译。

F6 当前完成 58/73。7.2 继续跟踪语言区域、存储和日志配置，以及剩余宿主端口契约。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
