# SDK Store 丢包重放与同步检查点

原生 Store 写入原先只有本地记录，重开绑定后没有可恢复的云同步批次。先添加 `should_replay_store_batch_after_reopening_the_binding` 并接入最小方法桩，测试实际退出，报出 `not yet implemented: cloud Store synchronization is not implemented`。

SQLite 和 IndexedDB 将本地键与变更代次存到同一事务。发送前冻结请求体与 UUIDv7 请求 ID，收到有效回执后再清除对应代次。回执丢失时重新绑定，SDK 重发原批次。测试还覆盖冲突后保存败方值、使用新请求 ID 按服务端版本重推、续用拉取游标，以及应用账号隔离。

UniFFI 要求导出的 future 能在线程之间移动。应用令牌重试使用 SDK 内部的异步借用回调。原生绑定将云同步派发到现有 SDK 实例的本地执行器，再由 UniFFI 等待结果。Swift 样例用同次构建的 Rust 静态库验证回执编解码，绕过本机已记录的 Mach-O 动态库裁剪问题。 [既有链接问题](BugFix-20261202-native-sdk-management-paths.md)

macOS 的 WASM 合同测试沿用 `sdk/scripts/setup-wasm-toolchain.sh`，显式选择支持 WASM 的 LLVM 编译器及归档器。Chrome 中两项 IndexedDB 用例通过。 [阶段回执](../handoff/TASK-SNAPSHOT-2026-12-05-f6-sdk-store-sync.md)

双设备实库验收首次在 device A 推送处返回 `9001`。本机原生账号夹具的签发域代理只注册了 `/oauth2`，请求未抵达 Open API。补充 Store 的 GET 和 POST 代理，转发原方法、查询参数和请求 ID，并赋予测试服务登录实际用于 Store 的文件表权限。两端使用不同设备签名密钥和 SQLite 路径，经真实 Auth 绑定到同一账号后，验证二进制同步、并发版本冲突、胜出值传播与 PostgreSQL 删除墓碑。 [实库用例](../../crates/mp-server/tests/support/native_account_store.rs)
