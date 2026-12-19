# F6 7.2 原生 Store 后端选择

Swift 和 Kotlin 宿主可在 `build()` 前调用 `setStorageBackend`，选择磁盘 SQLite 或实例内存 Store。默认保留原有磁盘布局。内存数据与同步检查点随 SDK 实例保存，保留数据的解绑可重新读取。显式清理只作用于当前应用。关闭 SDK 后切回 SQLite 可读取此前的磁盘数据。原生选择 IndexedDB 返回 `9012`，浏览器继续使用 IndexedDB。 [接口与示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用-store-后端) [问题记录](../bugfix/BugFix-20261206-native-store-backend.md)

开启群组与 P2P 的内核 1,131 项单测通过，7 项沿用既有忽略设置。设备会话和基础服务 59 项通过，覆盖内存配额、同根切换、重绑隔离和未确认同步批次回放。Chromium 的 IndexedDB 2 项通过。本机 Docker PostgreSQL 17、Redis 7 和分发服务合同 2 项通过，分别核对默认持久 Store 配额以及实际原生票据下的内存 Store 重绑。 [内核回归](../../sdk/core/tests/platform_device_session.rs) [实库合同](../../crates/mp-server/tests/support/native_account_files.rs)

无 IM 和标准 FFI 配置分别通过 97 项和 171 项。Swift 链接原生库验证同一个存储根的活跃实例拒绝换后端及关闭后重新构建，Kotlin 示例通过 Android Release 编译。

F6 当前完成 58/73。7.2 继续跟踪日志和其余宿主端口。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
