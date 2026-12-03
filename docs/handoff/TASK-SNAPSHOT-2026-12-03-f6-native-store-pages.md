# F6 应用 Store 分页与批量清理

Swift 和 Kotlin 平台 SDK 新增 `AppSession.store().query()` 和 `clear()`。分页按字面前缀筛选未过期记录，游标限定同一应用和前缀。批量清理原子删除当前应用的 Store 记录，并返回实际删除数。无需变更已存数据格式。 [接入示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用本地-store)

- SQLite 的 36 项设备会话合同通过，覆盖前缀字面匹配、过期跳过、下一页、隔离删除和退出拒绝。
- Chrome 的实际 IndexedDB 合同通过，覆盖 Unicode 前缀、续页、批量清理及应用和 SDK 实例隔离。
- 两个 Swift 宿主通过本机 Auth、PostgreSQL 17.12 与 Wire2 合同，核对分页字节值、清理计数和退出后旧句柄失效。在线互发两条私聊，断线重连后补齐五条。
- Android ARM64 AAR 核对 1,036 个 UniFFI 导出。Kotlin 单测 57 项通过、1 项因缺少视频夹具跳过。使用 dev 原生库验证，尚未运行 Android 真机。 [验收回执](../gates/evidence/f6-local-native-store-pages/receipt.json)

F6 仍为 47/73 项。7.2 的后续工作包括 Store 云同步、应用级 `AuthClient` 以及旧 `AuthManager` 调用迁移。
