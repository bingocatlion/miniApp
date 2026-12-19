# F6 8.3 原生应用动画入口

Swift 与 Kotlin 宿主通过 `AppSession.media().animation()` 获取 Lottie/TGS 管理器。该入口随 `host` 和 `animation` 特性生成。管理器绑定创建时的应用与票据。独立原生动画构建继续提供宿主构造入口。 [绑定与示例](../detailed-design/sdk/bindings.md) [问题记录](../bugfix/BugFix-20261206-native-animation-entry.md)

本机 Docker PostgreSQL 17 与 Redis 7 通过原生绑定验收。仅批准 `media` 的应用返回 `3004`，同时批准 `media` 和 `animation` 的应用读取 Lottie 帧数，关闭启动票据后已有管理器及新的获取请求均返回 `1302`。Swift 调用示例类型检查和 Android Kotlin Release 编译通过。 [实库合同](../../crates/mp-server/tests/support/native_account_virtual_files.rs) [生成合同](../../sdk/bindings-ffi/tests/host_foundation_test.rs)

F6 保持 57/73。8.3 继续跟踪 APNG 解码与时钟。当前回归覆盖应用授权、Lottie 元数据和绑定生成。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
