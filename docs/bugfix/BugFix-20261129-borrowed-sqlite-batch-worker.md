# BF-20261129-21 · 借用 IM SQLite 批次在阻塞线程执行 SQL

## 复现

在单线程 Tokio 上提交借用批次，并使用另一条真实 SQLite 连接持有写锁。旧实现要等持锁线程两秒超时释放，随后才同步返回 `Ok(true)`。测试报出 `borrowed SQLite batch occupied the executor until lock release`。

## 修复

阻塞工作线程取得连接访问权，打开事务并接收借用批次发出的 SQL 操作。借用回调仍可修改调用方持有的批次状态。工作线程在回调成功后提交。回调失败或调用方取消时回滚，恢复原连接后才释放访问权。自有批次继续在同一个阻塞任务执行回调和 SQL。

## 验证

真实 SQLite 写锁回归验证等待期间可调度其他任务，并在释放写锁后提交 IM 游标和确认位点。取消回归在两次写入后丢弃借用回调。另一条 SQLite 连接读不到未提交数据，原连接在回滚后可再次提交同一批次。 [回归示例](../../sdk/core/src/im/sync/updates/native_storage.rs)

默认 SDK 360 项通过。原生 IM/P2P 与 SQLite 套件 1,487 项通过，其中分片队列和 SQLite 存储两项指定测试目标共 56 项通过。Chrome WASM 18 项通过。
