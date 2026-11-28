# BF-20261129-08 · IM SQLite 游标写入阻塞执行器

## 复现

第二个 SQLite 连接持有 `BEGIN IMMEDIATE` 写锁。在 Tokio 单线程运行时保存 Wire2 设备游标，同一执行器中的让出分支无法释放写锁。旧实现等外部兜底线程释放锁后才完成保存，测试记录 `cursor write finished before the executor could yield: Ok(())`。

## 修复

`SdkClient::initialize` 在阻塞线程打开原生更新库并执行迁移。`RusqliteUpdatesStorage` 的独立读写先异步获取连接访问权，再将 SQL 送到阻塞线程。操作提交后由工作线程持有访问权直至结束，调用方取消等待时后续操作仍按连接顺序进入。首次创建消息空洞在一条 SQL 中检查并写入。

SQLite 批量写接口接受借用的 `UpdatesWriteBatch`。它也先异步排队获取连接，之后继续在事务连接内直接执行更新、游标及回滚。原生批量事务整体迁移到阻塞线程由 F6 3.6 继续跟踪。

## 验证

修复后的单线程测试可在数据库等待期间释放写锁，并通过同一账号和设备作用域恢复完整的 64 位 PTS。IM SQLite 单测 14 项通过，1 项手动性能测试保持忽略。

默认 SDK 串行运行 358 项通过，51 项既有忽略。`im,p2p` 运行 1,474 项通过、68 项既有忽略，涵盖 58 项 Wire2 同步合同和 `rusqlite_storage_tests` 的 11 项用例。WASM `im,file` 编译、OpenSpec 严格校验和 DD 引用检查通过。
