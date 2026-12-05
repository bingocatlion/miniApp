# 原生应用 Store 后端选择

原生应用 Store 之前始终创建或打开应用目录中的 SQLite 文件。`setStorageBackend` 现在可选择 `Sqlite` 或 `Memory`。内存模式使用同样的 SQLite 表、配额事务及云同步检查点格式。每个 SDK 实例按应用保存内存连接，保留数据的解绑会撤销旧票据，但允许新票据继续读取当前实例的数据。清理应用时释放对应的内存连接。实例关闭后释放所有内存 Store。 [原生 API 与示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用-store-后端)

默认布局仍为每应用 `app-kv.sqlite3`。同一存储根的活动实例要求后端配置一致。关闭后切换到内存会打开一个空 Store，之后重新选择 SQLite 可读取已有磁盘记录。两种模式验证启动票据、额度、过期和批次回放。原生绑定收到 `IndexedDb` 时返回 `9012`。 [绑定回归](../../sdk/bindings-ffi/tests/host_foundation_test.rs) [生命周期与同步回归](../../sdk/core/tests/platform_device_session.rs)
