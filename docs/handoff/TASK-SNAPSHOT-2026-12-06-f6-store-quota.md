# F6 7.2 应用 Store 本地配额

Swift 和 Kotlin 宿主可用 `setStoreLimitBytes` 设置每应用上限，默认 10 MiB。`StoreClient.info()` 返回有效记录数、逻辑字节数和上限。SQLite 和 IndexedDB 在写事务中核对额度。超限返回 `1304`，相关写入与云同步检查点一起回滚。 [接口与示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用-store-配额) [回归记录](../bugfix/BugFix-20261206-store-quota.md)

默认内核配置通过 280 项，沿用 2 项忽略配置。IM/P2P 的设备会话和基础服务通过 56 项。原生无 IM 与标准 FFI 配置分别通过 96 项和 170 项。Swift 链接实际静态库验证了配额配置和存储根复用规则，Kotlin 配额与用量示例通过 Release 编译。实际 Chromium 的 IndexedDB 通过 2 项，覆盖跨批统计和云同步。Docker PostgreSQL 17、Redis 7、Auth 和分发服务通过 2 项，覆盖真实票据下的原生 `1304` 和两设备同步。 [原生实库](../../crates/mp-server/tests/support/native_account_files.rs) [浏览器合同](../../sdk/core/tests/wasm_app_store.rs)

IM/P2P 全量内核单测有 6 项既有失败。干净的上一提交 `3a3ca54e` 复现相同用例。F6 当前完成 58/73，7.2 继续跟踪存储后端选择、日志及其余宿主端口。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
